import { expect, test, type Page } from "@playwright/test";
import { crc32, deflateSync } from "node:zlib";
import { REPORT_ONLY } from "./console";

const errors: string[] = [];

test.beforeEach(async ({ page }) => {
  errors.length = 0;
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => {
    // The account API is not part of the static preview server.
    if (m.type() === "error" && !/api\/v1|Failed to load resource/.test(m.text()) && !REPORT_ONLY.test(m.text())) errors.push(m.text());
  });
  await page.goto("/");
  await expect(page.getByRole("button", { name: "New…" })).toBeEnabled();
});

test.afterEach(() => {
  expect(errors, errors.join("\n")).toEqual([]);
});

/** An 8-bit RGB PNG whose pixels are `f(x, y)`. */
function png(w: number, h: number, f: (x: number, y: number) => [number, number, number]): Buffer {
  const chunk = (type: string, body: Buffer) => {
    const typed = Buffer.concat([Buffer.from(type, "ascii"), body]);
    const len = Buffer.alloc(4);
    len.writeUInt32BE(body.length);
    const crc = Buffer.alloc(4);
    crc.writeUInt32BE(crc32(typed));
    return Buffer.concat([len, typed, crc]);
  };
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(w, 0);
  ihdr.writeUInt32BE(h, 4);
  ihdr[8] = 8;
  ihdr[9] = 2;
  const rows: Buffer[] = [];
  for (let y = 0; y < h; y++) {
    const row = Buffer.alloc(1 + w * 3);
    for (let x = 0; x < w; x++) row.set(f(x, y), 1 + x * 3);
    rows.push(row);
  }
  return Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), chunk("IHDR", ihdr), chunk("IDAT", deflateSync(Buffer.concat(rows))), chunk("IEND", Buffer.alloc(0))]);
}

async function open(page: Page, name: string, f: (x: number, y: number) => [number, number, number]) {
  const chooser = page.waitForEvent("filechooser");
  await page.keyboard.press("Control+o");
  await (await chooser).setFiles({ name, mimeType: "image/png", buffer: png(320, 240, f) });
  await expect(page.getByRole("tab", { name: new RegExp(name.replace(".", "\\.")) })).toBeVisible();
}

async function menu(page: Page, ...path: string[]) {
  for (const [i, label] of path.entries()) await page.getByRole("menuitem", { name: label, exact: i < path.length - 1 }).click();
}

const history = (page: Page) => page.getByRole("list", { name: "History states" });

async function center(page: Page): Promise<[number, number]> {
  const box = await page.getByTestId("render-canvas").boundingBox();
  if (!box) throw new Error("no render canvas");
  return [box.x + box.width / 2, box.y + box.height / 2];
}

/** RGB of the screen pixel `dx`, `dy` CSS pixels from the canvas center. */
async function shown(page: Page, dx = 0, dy = 0): Promise<[number, number, number]> {
  const [cx, cy] = await center(page);
  const shot = await page.screenshot({ clip: { x: Math.round(cx + dx), y: Math.round(cy + dy), width: 1, height: 1 } });
  return page.evaluate(async (b64) => {
    const bytes = Uint8Array.from(atob(b64), (ch) => ch.charCodeAt(0));
    const bmp = await createImageBitmap(new Blob([bytes], { type: "image/png" }));
    const c = new OffscreenCanvas(1, 1);
    const g = c.getContext("2d")!;
    g.drawImage(bmp, 0, 0);
    const d = g.getImageData(0, 0, 1, 1).data;
    return [d[0]!, d[1]!, d[2]!] as [number, number, number];
  }, shot.toString("base64"));
}

const near = (p: [number, number, number], q: [number, number, number]) => p.every((v, i) => Math.abs(v - q[i]!) < 12);

/** Exports the active document as PNG and returns the file's bytes. */
async function exportPng(page: Page): Promise<Buffer> {
  await menu(page, "File", "Export As…");
  const dlg = page.getByRole("dialog", { name: "Export As" });
  const download = page.waitForEvent("download");
  await dlg.getByRole("button", { name: "Export" }).click();
  const file = await download;
  const { readFileSync } = await import("node:fs");
  return readFileSync(await file.path());
}

const neutral = (p: [number, number, number]) => Math.abs(p[0] - p[1]) <= 3 && Math.abs(p[1] - p[2]) <= 3;

test("Grayscale and Duotone convert, show their inks and export them", async ({ page }) => {
  await open(page, "red.png", () => [200, 40, 40]);
  await expect(page.getByText("RGB Color", { exact: false }).first()).toBeVisible();
  await menu(page, "Image", "Mode", "Grayscale");
  const ask = page.getByRole("dialog", { name: "Grayscale" });
  await expect(ask.getByText("Discard color information?")).toBeVisible();
  await ask.getByRole("button", { name: "Discard" }).click();
  await expect(history(page).getByRole("button", { name: "Grayscale", exact: true })).toBeVisible();
  await expect.poll(async () => neutral(await shown(page)), { message: "the image is gray" }).toBe(true);
  await menu(page, "Window", "Channels");
  const channels = page.getByRole("list", { name: "Channels" });
  await expect(channels.getByText("Gray", { exact: true })).toBeVisible();

  // Duotone: a second, orange ink tints the image on screen.
  await menu(page, "Image", "Mode", "Duotone…");
  const duo = page.getByRole("dialog", { name: "Duotone Options" });
  await duo.getByRole("combobox", { name: "Type" }).selectOption({ label: "Duotone" });
  await expect(duo.getByRole("textbox", { name: "Ink 2 name" })).toHaveValue("Ink 2");
  await expect.poll(async () => neutral(await shown(page)), { message: "the preview is tinted" }).toBe(false);
  await duo.getByRole("button", { name: "OK" }).click();
  await expect(history(page).getByRole("button", { name: "Duotone", exact: true })).toBeVisible();
  await expect(channels.getByText("Duotone", { exact: true })).toBeVisible();
  const tinted = await shown(page);
  expect(tinted[0]).toBeGreaterThan(tinted[2] + 10);
  // The inks are in the exported file: an RGB PNG of the tinted image.
  const bytes = await exportPng(page);
  expect([2, 6]).toContain(bytes[25]);

  // RGB Color keeps the look and returns the color channels.
  await menu(page, "Image", "Mode", "RGB Color");
  await expect(history(page).getByRole("button", { name: "RGB Color", exact: true })).toBeVisible();
  await expect(channels.getByText("RGB", { exact: true })).toBeVisible();
  await expect.poll(async () => near(await shown(page), tinted), { message: "the inks became pixels" }).toBe(true);
});

test("Indexed Color builds a color table and exports a palette PNG", async ({ page }) => {
  await open(page, "ramp.png", (x) => [Math.round((x * 255) / 319), 128, 255 - Math.round((x * 255) / 319)]);
  await menu(page, "Image", "Mode", "Indexed Color…");
  const dlg = page.getByRole("dialog", { name: "Indexed Color" });
  await dlg.getByRole("combobox", { name: "Palette" }).selectOption({ label: "Uniform" });
  await dlg.getByRole("textbox", { name: "Colors" }).fill("8");
  await dlg.getByRole("textbox", { name: "Colors" }).press("Enter");
  await dlg.getByRole("combobox", { name: "Forced" }).selectOption({ label: "None" });
  await dlg.getByRole("checkbox", { name: "Transparency" }).uncheck();
  await dlg.getByRole("combobox", { name: "Dither" }).selectOption({ label: "None" });
  await dlg.getByRole("button", { name: "OK" }).click();
  await expect(history(page).getByRole("button", { name: "Indexed Color", exact: true })).toBeVisible();
  await expect(page.getByText("Indexed Color", { exact: false }).first()).toBeVisible();
  // Two levels per channel: every channel is 0 or 255.
  await expect.poll(async () => (await shown(page, -100, 0)).every((v) => v < 8 || v > 247), { message: "colors are from the table" }).toBe(true);
  await page.getByRole("menuitem", { name: "Image" }).click();
  await page.getByRole("menuitem", { name: "Mode", exact: true }).click();
  await expect(page.getByRole("menuitem", { name: "16 Bits/Channel" })).toBeDisabled();
  await page.keyboard.press("Escape");

  const bytes = await exportPng(page);
  expect(bytes[25]).toBe(3);
  const plte = bytes.indexOf("PLTE");
  expect(plte).toBeGreaterThan(0);
  expect(bytes.readUInt32BE(plte - 4) / 3).toBeLessThanOrEqual(8);

  // Color Table ▸ Grayscale: the image becomes gray through its table.
  await menu(page, "Image", "Mode", "Color Table…");
  const table = page.getByRole("dialog", { name: "Color Table" });
  await expect(table.getByRole("button", { name: /^Color 0:/ })).toBeVisible();
  await table.getByRole("combobox", { name: "Table" }).selectOption({ label: "Grayscale" });
  await table.getByRole("button", { name: "OK" }).click();
  await expect(history(page).getByRole("button", { name: "Color Table", exact: true })).toBeVisible();
  await expect.poll(async () => neutral(await shown(page, -100, 0)), { message: "the table is gray" }).toBe(true);
  await page.keyboard.press("Control+z");
  await expect.poll(async () => neutral(await shown(page, -100, 0)), { message: "undo restores the table" }).toBe(false);
});

test("Lab Color and CMYK Color convert, expose channels and round-trip PSD", async ({ page }) => {
  await open(page, "neon.png", () => [0, 255, 0]);
  await menu(page, "Window", "Channels");
  const channels = page.getByRole("list", { name: "Channels" });

  // Convert to Lab Color: keeps vibrant green, exposes Lightness / a / b channels.
  await menu(page, "Image", "Mode", "Lab Color");
  await expect(history(page).getByRole("button", { name: "Lab Color", exact: true })).toBeVisible();
  await expect(channels.getByText("Lab", { exact: true })).toBeVisible();
  await expect(channels.getByText("Lightness", { exact: true })).toBeVisible();

  // Convert to CMYK Color: compresses neon green into process gamut, exposes C/M/Y/K channels.
  await menu(page, "Image", "Mode", "CMYK Color");
  await expect(history(page).getByRole("button", { name: "CMYK Color", exact: true })).toBeVisible();
  await expect(channels.getByText("CMYK", { exact: true })).toBeVisible();
  await expect(channels.getByText("Cyan", { exact: true })).toBeVisible();
  await expect(channels.getByText("Black", { exact: true })).toBeVisible();
  await expect
    .poll(
      async () => {
        const [, g] = await shown(page);
        return g < 235 && g > 170;
      },
      { message: "neon green compresses to process CMYK gamut" },
    )
    .toBe(true);

  // Ctrl-click Cyan channel to load a selection from it.
  await channels.getByText("Cyan", { exact: true }).click({ modifiers: ["Control"] });
  await expect(history(page).getByRole("button", { name: "Load Channel", exact: true })).toBeVisible();

  // Export layered CMYK PSD (header color mode 4) and reopen it.
  await menu(page, "File", "Export As…");
  const dlg = page.getByRole("dialog", { name: "Export As" });
  await dlg.getByRole("combobox", { name: "Format" }).selectOption("psd");
  const download = page.waitForEvent("download");
  await dlg.getByRole("button", { name: "Export" }).click();
  const file = await download;
  const { readFileSync } = await import("node:fs");
  const psdBytes = readFileSync(await file.path());
  expect(psdBytes.subarray(0, 4).toString("ascii")).toBe("8BPS");
  expect(psdBytes.readUInt16BE(24)).toBe(4);

  const chooser = page.waitForEvent("filechooser");
  await page.keyboard.press("Control+o");
  await (await chooser).setFiles({ name: "cmyk-roundtrip.psd", mimeType: "image/vnd.adobe.photoshop", buffer: psdBytes });
  await expect(page.getByRole("tab", { name: /cmyk-roundtrip\.psd/ })).toBeVisible();
  await expect(channels.getByText("CMYK", { exact: true })).toBeVisible();
});
