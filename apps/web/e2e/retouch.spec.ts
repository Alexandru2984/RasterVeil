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

const LIGHT = 200;
const DARK = 60;

/** An 8-bit RGB PNG of grey horizontal stripes (10 px period) with a red square in the middle. */
function stripesWithDefect(w: number, h: number, defect: number): Buffer {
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
    for (let x = 0; x < w; x++) {
      const inDefect = Math.abs(x - w / 2) < defect / 2 && Math.abs(y - h / 2) < defect / 2;
      const v = Math.floor(y / 5) % 2 === 0 ? LIGHT : DARK;
      row.set(inDefect ? [230, 20, 20] : [v, v, v], 1 + x * 3);
    }
    rows.push(row);
  }
  const idat = deflateSync(Buffer.concat(rows));
  return Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), chunk("IHDR", ihdr), chunk("IDAT", idat), chunk("IEND", Buffer.alloc(0))]);
}

async function openPng(page: Page, name: string, buffer: Buffer) {
  const chooser = page.waitForEvent("filechooser");
  await page.keyboard.press("Control+o");
  await (await chooser).setFiles({ name, mimeType: "image/png", buffer });
  await expect(page.getByRole("tab", { name: new RegExp(name.replace(".", "\\.")) })).toBeVisible();
}

/** RGB shown at an offset from the center of the canvas, in screen pixels. */
async function shown(page: Page, dx = 0, dy = 0): Promise<[number, number, number]> {
  const box = await page.getByTestId("render-canvas").boundingBox();
  if (!box) throw new Error("no render canvas");
  const shot = await page.screenshot({ clip: { x: Math.round(box.x + box.width / 2 + dx), y: Math.round(box.y + box.height / 2 + dy), width: 1, height: 1 } });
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

/** Grey, and one of the two stripe values: the red defect is gone. */
async function expectRepaired(page: Page) {
  await expect
    .poll(async () => {
      const [r, g, b] = await shown(page);
      return Math.abs(r - g) <= 4 && Math.abs(g - b) <= 4 && (Math.abs(r - LIGHT) <= 8 || Math.abs(r - DARK) <= 8);
    }, { message: "the center shows a stripe, not the red defect" })
    .toBe(true);
}

async function drag(page: Page, from: [number, number], to: [number, number]) {
  const box = await page.getByTestId("viewport").boundingBox();
  if (!box) throw new Error("no viewport");
  const cx = box.x + box.width / 2;
  const cy = box.y + box.height / 2;
  await page.mouse.move(cx + from[0], cy + from[1]);
  await page.mouse.down();
  for (let i = 1; i <= 8; i++) await page.mouse.move(cx + from[0] + ((to[0] - from[0]) * i) / 8, cy + from[1] + ((to[1] - from[1]) * i) / 8);
  await page.mouse.up();
}

test("content-aware fill replaces a selected defect with the surrounding texture", async ({ page }) => {
  await openPng(page, "stripes.png", stripesWithDefect(400, 300, 40));
  await expect.poll(async () => (await shown(page))[0], { message: "the red defect is shown" }).toBeGreaterThan(200);

  await page.keyboard.press("m");
  await drag(page, [-70, -70], [70, 70]);
  await page.getByRole("menuitem", { name: "Edit" }).click();
  await page.getByRole("menuitem", { name: "Content-Aware Fill…" }).click();
  const dlg = page.getByRole("dialog", { name: "Content-Aware Fill" });
  await expect(dlg.getByRole("radio", { name: "Around the selection" })).toBeChecked();
  await dlg.getByRole("button", { name: "OK" }).click();
  await expect(dlg).toBeHidden();
  await expect(page.getByRole("list", { name: "History states" }).getByRole("button", { name: "Content-Aware Fill" })).toBeVisible();
  await expectRepaired(page);
});

test("the spot healing brush repairs a defect in content-aware mode", async ({ page }) => {
  await openPng(page, "spot.png", stripesWithDefect(400, 300, 12));
  await page.keyboard.press("j");
  await expect(page.getByRole("radio", { name: "Content-Aware" })).toBeChecked();
  await drag(page, [-2, 0], [2, 0]);
  await expect(page.getByRole("list", { name: "History states" }).getByRole("button", { name: "Spot Healing Brush" })).toBeVisible();
  await expectRepaired(page);
});
