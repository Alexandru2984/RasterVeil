import { expect, test, type Page } from "@playwright/test";
import { crc32, deflateSync } from "node:zlib";
import { REPORT_ONLY } from "./console";
import { testCmykProfile } from "./icc";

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

test("Proof Setup, Proof Colors, Gamut Warning, CMYK readouts and CMYK export", async ({ page }) => {
  // Saturated red on the left, an in-gamut blue gray on the right.
  await open(page, "proof.png", (x) => (x < 160 ? [255, 0, 0] : [150, 160, 170]));
  // Without a profile, Proof Colors opens Proof Setup.
  await page.keyboard.press("Control+y");
  const setup = page.getByRole("dialog", { name: "Proof Setup" });
  await expect(setup.getByText("No CMYK profile")).toBeVisible();
  const chooser = page.waitForEvent("filechooser");
  await setup.getByRole("button", { name: "Load Profile…" }).click();
  await (await chooser).setFiles({ name: "test-press.icc", mimeType: "application/vnd.iccprofile", buffer: testCmykProfile() });
  await expect(setup.getByText("RasterVeil test press")).toBeVisible();
  await setup.getByRole("button", { name: "Done" }).click();
  await expect(setup).toBeHidden();

  // Proof Colors: the red the press cannot print is shown duller; the gray is kept.
  await page.keyboard.press("Control+y");
  await expect(page.getByText("Proof: RasterVeil test press")).toBeVisible();
  await expect
    .poll(
      async () => {
        const [r, g] = await shown(page, -60, 0);
        return r > g + 30 && g > 20;
      },
      { message: "red is proofed" },
    )
    .toBe(true);
  await expect.poll(async () => near(await shown(page, 60, 0), [150, 160, 170]), { message: "gray is kept" }).toBe(true);
  // Gamut Warning paints out-of-gamut colors gray.
  await page.keyboard.press("Control+Shift+y");
  await expect.poll(async () => near(await shown(page, -60, 0), [128, 128, 128]), { message: "red is out of gamut" }).toBe(true);
  await expect.poll(async () => near(await shown(page, 60, 0), [150, 160, 170]), { message: "gray stays in gamut" }).toBe(true);
  await page.keyboard.press("Control+Shift+y");
  await page.keyboard.press("Control+y");
  await expect(page.getByText("Proof: RasterVeil test press")).toBeHidden();
  await expect.poll(async () => near(await shown(page, -60, 0), [255, 0, 0]), { message: "the proof is off" }).toBe(true);

  // The Info panel reads CMYK under the pointer.
  // Window ▸ Info toggles the panel, which may already be open.
  if (!(await page.getByText("X, Y", { exact: true }).isVisible())) await menu(page, "Window", "Info");
  const [cx, cy] = await center(page);
  await page.mouse.move(cx - 60, cy);
  await expect(page.getByText(/^\d+% \d+% \d+% \d+%$/)).toBeVisible();

  // CMYK TIFF with the profile embedded.
  await menu(page, "File", "Export As…");
  const dlg = page.getByRole("dialog", { name: "Export As" });
  await dlg.getByRole("combobox", { name: "Format" }).selectOption({ label: "TIFF" });
  await dlg.getByRole("radio", { name: "CMYK" }).click();
  await expect(dlg.getByText(/CMYK separations made with “RasterVeil test press”/)).toBeVisible();
  const download = page.waitForEvent("download");
  await dlg.getByRole("button", { name: "Export" }).click();
  const { readFileSync } = await import("node:fs");
  const tiff = readFileSync(await (await download).path());
  expect([...tiff.subarray(0, 4)]).toEqual([0x49, 0x49, 0x2a, 0]);
  expect(tiff.indexOf("mft2")).toBeGreaterThan(0);

  // The profile is kept in this browser: a new page of the same browser
  // context (and IndexedDB) has it. A reload would ask about the unsaved
  // document in some browsers.
  const again = await page.context().newPage();
  await again.goto("/");
  await expect(again.getByRole("button", { name: "New…" })).toBeEnabled();
  await again.getByRole("menuitem", { name: "View" }).click();
  await again.getByRole("menuitem", { name: "Proof Setup…" }).click();
  const setup2 = again.getByRole("dialog", { name: "Proof Setup" });
  await expect(setup2.getByText("RasterVeil test press")).toBeVisible();
  await setup2.getByRole("button", { name: "Remove" }).click();
  await expect(setup2.getByText("No CMYK profile")).toBeVisible();
  await again.close();
});
