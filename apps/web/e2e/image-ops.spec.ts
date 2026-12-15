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

test("Apply Image and Calculations blend channels of open documents", async ({ page }) => {
  await open(page, "red.png", () => [255, 0, 0]);
  // Left half white, right half black.
  await open(page, "split.png", (x) => (x < 160 ? [255, 255, 255] : [0, 0, 0]));

  // Multiplying red.png into the white half turns it red.
  await menu(page, "Image", "Apply Image…");
  const apply = page.getByRole("dialog", { name: "Apply Image" });
  await apply.getByRole("combobox", { name: "Source document" }).selectOption({ label: "red.png" });
  await apply.getByRole("combobox", { name: "Blending" }).selectOption({ label: "Multiply" });
  // The preview shows on the canvas before OK.
  await expect.poll(async () => near(await shown(page, -40, 0), [255, 0, 0]), { message: "the preview is red" }).toBe(true);
  await apply.getByRole("button", { name: "OK" }).click();
  await expect(history(page).getByRole("button", { name: "Apply Image", exact: true })).toBeVisible();
  expect(near(await shown(page, -40, 0), [255, 0, 0])).toBe(true);
  expect(near(await shown(page, 40, 0), [0, 0, 0])).toBe(true);

  // Subtract with an offset: the inverted green of red.png (white) minus the
  // image, plus 128 levels, clipped.
  await menu(page, "Image", "Apply Image…");
  await apply.getByRole("combobox", { name: "Source document" }).selectOption({ label: "red.png" });
  await apply.getByRole("combobox", { name: "Source channel" }).selectOption({ label: "Green" });
  await apply.getByRole("checkbox", { name: "Invert" }).check();
  await apply.getByRole("combobox", { name: "Blending" }).selectOption({ label: "Subtract" });
  await apply.getByRole("textbox", { name: "Offset" }).fill("128");
  await apply.getByRole("textbox", { name: "Offset" }).press("Enter");
  await apply.getByRole("button", { name: "OK" }).click();
  await expect(history(page).getByRole("button", { name: "Apply Image", exact: true })).toHaveCount(2);
  // Left (red): (1 − 1, 0 − 1, 0 − 1) + ½ → (½, 0, 0); right (black): 0 − 1 + ½ → 0.
  await expect.poll(async () => near(await shown(page, -40, 0), [128, 0, 0]), { message: "left is dark red" }).toBe(true);
  expect(near(await shown(page, 40, 0), [0, 0, 0])).toBe(true);
  await page.keyboard.press("Control+z");
  await expect(history(page).getByRole("button", { name: "Apply Image", exact: true })).toHaveCount(2);

  // Calculations into a new channel: split's red channel screened with red.png's red.
  await menu(page, "Image", "Calculations…");
  const calc = page.getByRole("dialog", { name: "Calculations" });
  await calc.getByRole("combobox", { name: "Source 1 channel" }).selectOption({ label: "Red" });
  await calc.getByRole("combobox", { name: "Source 2 document" }).selectOption({ label: "red.png" });
  await calc.getByRole("combobox", { name: "Source 2 channel" }).selectOption({ label: "Green" });
  await calc.getByRole("combobox", { name: "Blending" }).selectOption({ label: "Screen" });
  await calc.getByRole("button", { name: "OK" }).click();
  await expect(history(page).getByRole("button", { name: "Calculations", exact: true })).toBeVisible();
  await menu(page, "Window", "Channels");
  const channels = page.getByRole("list", { name: "Channels" });
  await channels.getByText("Alpha 1").click();
  await expect.poll(async () => (await shown(page, -40, 0))[0], { message: "the channel is white on the left" }).toBeGreaterThan(245);
  await expect.poll(async () => (await shown(page, 40, 0))[0], { message: "and black on the right" }).toBeLessThan(10);
  await channels.getByText("RGB", { exact: true }).click();

  // Calculations into a new document.
  await menu(page, "Image", "Calculations…");
  await calc.getByRole("combobox", { name: "Source 1 channel" }).selectOption({ label: "Red" });
  await calc.getByRole("checkbox", { name: "Invert" }).first().check();
  await calc.getByRole("combobox", { name: "Blending" }).selectOption({ label: "Normal" });
  await calc.getByRole("combobox", { name: "Result" }).selectOption({ label: "New Document" });
  await calc.getByRole("button", { name: "OK" }).click();
  await expect(page.getByRole("tab", { name: /Calculations/ })).toBeVisible();
  await expect.poll(async () => near(await shown(page, -40, 0), [0, 0, 0]), { message: "inverted red is black on the left" }).toBe(true);
  expect(near(await shown(page, 40, 0), [255, 255, 255])).toBe(true);
});

test("Trim removes a transparent or corner-colored border", async ({ page }) => {
  // A 20-pixel white frame around a teal center.
  await open(page, "frame.png", (x, y) => (x < 20 || y < 20 || x >= 300 || y >= 220 ? [255, 255, 255] : [0, 128, 128]));
  await expect(page.getByText("320 × 240 px", { exact: false })).toBeVisible();
  await menu(page, "Image", "Trim…");
  const trim = page.getByRole("dialog", { name: "Trim" });
  await trim.getByRole("radio", { name: "Bottom Right Pixel Color" }).check();
  await trim.getByRole("checkbox", { name: "Left" }).uncheck();
  await trim.getByRole("button", { name: "OK" }).click();
  await expect(history(page).getByRole("button", { name: "Trim", exact: true })).toBeVisible();
  await expect(page.getByText("300 × 200 px", { exact: false })).toBeVisible();
  // Nothing transparent to trim: the engine says so and nothing changes.
  await menu(page, "Image", "Trim…");
  await trim.getByRole("button", { name: "OK" }).click();
  await expect(page.getByText(/nothing to trim/)).toBeVisible();
  await expect(history(page).getByRole("button", { name: "Trim", exact: true })).toHaveCount(1);
  await page.keyboard.press("Control+z");
  await expect(page.getByText("320 × 240 px", { exact: false })).toBeVisible();
});
