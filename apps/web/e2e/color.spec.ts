import { crc32, deflateSync } from "node:zlib";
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

/** The ICC curve exponent 1.8 as u8Fixed8. */
const GAMMA = 461 / 256;

/**
 * A version 2 matrix/TRC RGB profile with ProPhoto RGB's D50 colorants and
 * a 1.8 gamma: wider than every built-in working space.
 */
function prophotoProfile(name: string): Buffer {
  const xyz = (x: number, y: number, z: number) => {
    const b = Buffer.alloc(20);
    b.write("XYZ ", 0, "ascii");
    [x, y, z].forEach((v, i) => b.writeInt32BE(Math.round(v * 65536), 8 + 4 * i));
    return b;
  };
  // textDescriptionType: ASCII description, then empty Unicode and
  // ScriptCode descriptions.
  const desc = Buffer.alloc(90 + name.length + 1);
  desc.write("desc", 0, "ascii");
  desc.writeUInt32BE(name.length + 1, 8);
  desc.write(name, 12, "ascii");
  const curve = Buffer.alloc(14);
  curve.write("curv", 0, "ascii");
  curve.writeUInt32BE(1, 8);
  curve.writeUInt16BE(Math.round(GAMMA * 256), 12);
  const tags: [string, Buffer][] = [
    ["desc", desc],
    ["wtpt", xyz(0.9642, 1, 0.8249)],
    ["rXYZ", xyz(0.7977, 0.288, 0)],
    ["gXYZ", xyz(0.1352, 0.7119, 0)],
    ["bXYZ", xyz(0.0313, 0.0001, 0.8249)],
    ["rTRC", curve],
    ["gTRC", curve],
    ["bTRC", curve],
  ];
  const pad = (n: number) => (n + 3) & ~3;
  const table = Buffer.alloc(4 + tags.length * 12);
  table.writeUInt32BE(tags.length, 0);
  const data: Buffer[] = [];
  let offset = 128 + table.length;
  tags.forEach(([sig, body], i) => {
    table.write(sig, 4 + i * 12, "ascii");
    table.writeUInt32BE(offset, 8 + i * 12);
    table.writeUInt32BE(body.length, 12 + i * 12);
    data.push(body, Buffer.alloc(pad(body.length) - body.length));
    offset += pad(body.length);
  });
  const header = Buffer.alloc(128);
  header.writeUInt32BE(offset, 0);
  header.writeUInt32BE(0x02100000, 8);
  header.write("mntrRGB XYZ ", 12, "ascii");
  header.writeUInt16BE(2026, 24);
  header.writeUInt16BE(1, 26);
  header.writeUInt16BE(1, 28);
  header.write("acsp", 36, "ascii");
  [0.9642, 1, 0.8249].forEach((v, i) => header.writeInt32BE(Math.round(v * 65536), 68 + 4 * i));
  return Buffer.concat([header, table, ...data]);
}

/** An 8-bit RGB PNG of one color with an embedded profile. */
function profiledPng(w: number, h: number, rgb: [number, number, number], profileName: string, profile: Buffer): Buffer {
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
  ihdr[8] = 8; // bits per channel
  ihdr[9] = 2; // RGB
  const iccp = Buffer.concat([Buffer.from(`${profileName}\0\0`, "latin1"), deflateSync(profile)]);
  const row = Buffer.concat([Buffer.from([0]), Buffer.from(Array.from({ length: w }, () => rgb).flat())]);
  const idat = deflateSync(Buffer.concat(Array.from({ length: h }, () => row)));
  return Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), chunk("IHDR", ihdr), chunk("iCCP", iccp), chunk("IDAT", idat), chunk("IEND", Buffer.alloc(0))]);
}

const srgbEncode = (v: number) => (v <= 0.0031308 ? 12.92 * v : 1.055 * v ** (1 / 2.4) - 0.055);

async function openFile(page: Page, name: string, buffer: Buffer) {
  const chooser = page.waitForEvent("filechooser");
  await page.keyboard.press("Control+o");
  await (await chooser).setFiles({ name, mimeType: "image/png", buffer });
  await expect(page.getByRole("tab", { name: new RegExp(name.replace(".", "\\.")) })).toBeVisible();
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

test("applies embedded ICC profiles when opening, on request and on screen", async ({ page }) => {
  const profile = prophotoProfile("E2E ProPhoto");
  const gray = 128;
  const png = profiledPng(64, 64, [gray, gray, gray], "E2E ProPhoto", profile);
  // How the profile's mid gray looks in sRGB: the same light, re-encoded.
  const intended = Math.round(255 * srgbEncode((gray / 255) ** GAMMA));
  expect(intended).toBeGreaterThan(gray + 10);

  // Default: converted on open into the smallest working space that holds
  // the profile, then displayed through sRGB with the intended color.
  await openFile(page, "converted.png", png);
  await expect(page.getByText("Converted from the embedded profile “E2E ProPhoto” to Rec. ITU-R BT.2020.")).toBeVisible();
  // One rounding step converting into 8-bit Rec. 2020, one for display.
  await expectShown(page, intended, 2);
  await page.getByRole("menuitem", { name: "File" }).click();
  await page.getByRole("menuitem", { name: "Export As…" }).click();
  const exportDlg = page.getByRole("dialog", { name: "Export As" });
  await expect(exportDlg.getByText("Convert to sRGB (from Rec. ITU-R BT.2020)")).toBeVisible();
  await exportDlg.getByRole("button", { name: "Cancel" }).click();

  // Keep unmanaged: the pixel values are shown unchanged until the profile
  // is applied with Image ▸ Color Space, which proposes Rec. 2020.
  await page.getByRole("menuitem", { name: "Edit" }).click();
  await page.getByRole("menuitem", { name: /Preferences/ }).click();
  const prefs = page.getByRole("dialog", { name: "Preferences" });
  await prefs.getByRole("radio", { name: "Keep unmanaged" }).click();
  await prefs.getByRole("button", { name: "Done" }).click();
  await openFile(page, "kept.png", png);
  await expect(page.getByText(/The embedded profile “E2E ProPhoto” was not applied/)).toBeVisible();
  await expectShown(page, gray, 0);
  await page.getByRole("menuitem", { name: "Image" }).click();
  await page.getByRole("menuitem", { name: "Color Space…" }).click();
  const dlg = page.getByRole("dialog", { name: "Color Space" });
  await expect(dlg.getByText(/embedded profile “E2E ProPhoto” not applied/)).toBeVisible();
  await expect(dlg.getByLabel("Working space")).toHaveValue("rec2020");
  await dlg.getByRole("button", { name: "OK" }).click();
  const history = page.getByRole("list", { name: "History states" });
  await expect(history.getByRole("button", { name: "Convert Color Space" })).toHaveAttribute("aria-current", "step");
  await expectShown(page, intended, 2);
  await page.keyboard.press("Control+z");
  await expect(history.getByRole("button", { name: "Opened" })).toHaveAttribute("aria-current", "step");
  await expectShown(page, gray, 0);
});
