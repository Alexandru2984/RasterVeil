import { expect, test, type Page } from "@playwright/test";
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

/** XYZ (D65) → linear Adobe RGB: a camera whose channels are Adobe RGB. */
const ADOBE_CAMERA = [2.04159, -0.56501, -0.34473, -0.96924, 1.87597, 0.04156, 0.01344, -0.11836, 1.01517];

/**
 * A little-endian DNG with an uncompressed 16-bit RGGB sensor image of a
 * flat patch of linear camera `level` (0–1), white balanced as shot.
 */
function flatDng(w: number, h: number, level: number): Buffer {
  const data = Buffer.alloc(w * h * 2);
  for (let i = 0; i < w * h; i++) data.writeUInt16LE(Math.round(level * 65535), i * 2);
  type Tag = [tag: number, type: number, values: number[]];
  const tags: Tag[] = [
    [254, 4, [0]],
    [256, 4, [w]],
    [257, 4, [h]],
    [258, 3, [16]],
    [259, 3, [1]],
    [262, 3, [32803]],
    [273, 4, [8]],
    [277, 3, [1]],
    [278, 4, [h]],
    [279, 4, [data.length]],
    [33421, 3, [2, 2]],
    [33422, 1, [0, 1, 1, 2]],
    [50706, 1, [1, 6, 0, 0]],
    [50717, 4, [65535]],
    [50721, 10, ADOBE_CAMERA],
    [50728, 5, [1, 1, 1]],
    [50778, 3, [21]],
  ];
  const size: Record<number, number> = { 1: 1, 3: 2, 4: 4, 5: 8, 10: 8 };
  const ifdAt = 8 + data.length;
  const entries = Buffer.alloc(2 + tags.length * 12 + 4);
  const extra: Buffer[] = [];
  let extraAt = ifdAt + entries.length;
  entries.writeUInt16LE(tags.length, 0);
  tags.forEach(([tag, type, values], i) => {
    const bytes = Buffer.alloc(values.length * size[type]!);
    values.forEach((v, k) => {
      if (type === 1) bytes.writeUInt8(v, k);
      else if (type === 3) bytes.writeUInt16LE(v, k * 2);
      else if (type === 4) bytes.writeUInt32LE(v, k * 4);
      else {
        const den = 100000;
        if (type === 5) bytes.writeUInt32LE(Math.round(v * den), k * 8);
        else bytes.writeInt32LE(Math.round(v * den), k * 8);
        bytes.writeUInt32LE(den, k * 8 + 4);
      }
    });
    const o = 2 + i * 12;
    entries.writeUInt16LE(tag, o);
    entries.writeUInt16LE(type, o + 2);
    entries.writeUInt32LE(values.length, o + 4);
    if (bytes.length <= 4) bytes.copy(entries, o + 8);
    else {
      entries.writeUInt32LE(extraAt, o + 8);
      extra.push(bytes);
      extraAt += bytes.length;
    }
  });
  const header = Buffer.from([0x49, 0x49, 0x2a, 0x00, 0, 0, 0, 0]);
  header.writeUInt32LE(ifdAt, 4);
  return Buffer.concat([header, data, entries, ...extra]);
}

/** The red channel shown at the center of the canvas. */
async function centerValue(page: Page): Promise<number> {
  const box = await page.getByTestId("render-canvas").boundingBox();
  if (!box) throw new Error("no render canvas");
  const shot = await page.screenshot({ clip: { x: Math.round(box.x + box.width / 2), y: Math.round(box.y + box.height / 2), width: 1, height: 1 } });
  return page.evaluate(async (b64) => {
    const bytes = Uint8Array.from(atob(b64), (ch) => ch.charCodeAt(0));
    const bmp = await createImageBitmap(new Blob([bytes], { type: "image/png" }));
    const c = new OffscreenCanvas(1, 1);
    const g = c.getContext("2d")!;
    g.drawImage(bmp, 0, 0);
    return g.getImageData(0, 0, 1, 1).data[0]!;
  }, shot.toString("base64"));
}

async function expectShown(page: Page, value: number, tolerance: number) {
  await expect.poll(async () => Math.abs((await centerValue(page)) - value) <= tolerance, { message: `canvas shows ${value} ± ${tolerance}` }).toBe(true);
}

const srgb = (v: number) => Math.round(255 * (v <= 0.0031308 ? 12.92 * v : 1.055 * v ** (1 / 2.4) - 0.055));

test("a DNG opens into Camera Raw and its adjustments develop the photo", async ({ page }) => {
  const chooser = page.waitForEvent("filechooser");
  await page.keyboard.press("Control+o");
  await (await chooser).setFiles({ name: "flat.dng", mimeType: "image/x-adobe-dng", buffer: flatDng(64, 48, 0.18) });
  await expect(page.getByRole("tab", { name: /flat\.dng/ })).toBeVisible();

  // The raw file is developed (18 % gray stays neutral 18 % gray) and
  // Camera Raw opens over it.
  const dlg = page.getByRole("dialog", { name: "Camera Raw Filter" });
  await expect(dlg).toBeVisible();
  await expectShown(page, srgb(0.18), 3);

  // One stop of exposure doubles the linear value, previewed live.
  const exposure = dlg.getByRole("textbox", { name: "Exposure" });
  await exposure.fill("1");
  await exposure.press("Enter");
  await expectShown(page, srgb(0.36), 4);
  await dlg.getByRole("button", { name: "OK" }).click();
  await expect(dlg).toBeHidden();
  await expect(page.getByRole("list", { name: "History states" }).getByRole("button", { name: "Camera Raw Filter" })).toBeVisible();
  await expectShown(page, srgb(0.36), 4);

  // Filter ▸ Camera Raw Filter… reopens it; Cancel leaves the image alone.
  await page.keyboard.press("Control+Shift+A");
  await expect(dlg).toBeVisible();
  await dlg.getByRole("textbox", { name: "Exposure" }).fill("-2");
  await dlg.getByRole("textbox", { name: "Exposure" }).press("Enter");
  await expectShown(page, srgb(0.09), 4);
  await dlg.getByRole("button", { name: "Cancel" }).click();
  await expectShown(page, srgb(0.36), 4);
});

/** Minimal little-endian Olympus ORF (`IIRO`) with uncompressed 16-bit Bayer pixels. */
function flatOrf(w: number, h: number, level: number): Buffer {
  const buf = flatDng(w, h, level);
  // Swap magic `II*\0` -> `IIRO` and rename tag 50706 (DNGVersion) to an ignored tag.
  buf[2] = 0x52; // 'R'
  buf[3] = 0x4f; // 'O'
  const ifdAt = buf.readUInt32LE(4);
  const count = buf.readUInt16LE(ifdAt);
  for (let i = 0; i < count; i++) {
    const o = ifdAt + 2 + i * 12;
    if (buf.readUInt16LE(o) === 50706) buf.writeUInt16LE(50000, o);
  }
  return buf;
}

test("a proprietary camera RAW (.orf) develops and opens into Camera Raw", async ({ page }) => {
  const chooser = page.waitForEvent("filechooser");
  await page.keyboard.press("Control+o");
  await (await chooser).setFiles({ name: "sample.orf", mimeType: "image/x-olympus-orf", buffer: flatOrf(48, 32, 0.25) });
  await expect(page.getByRole("tab", { name: /sample\.orf/ })).toBeVisible();
  const dlg = page.getByRole("dialog", { name: "Camera Raw Filter" });
  await expect(dlg).toBeVisible();
  await dlg.getByRole("button", { name: "Cancel" }).click();
  await expect(dlg).toBeHidden();
});
