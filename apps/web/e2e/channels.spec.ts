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

const GRAY = 128;

/** An 8-bit RGB PNG of one flat gray. */
function grayPng(w: number, h: number): Buffer {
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
  const row = Buffer.alloc(1 + w * 3, GRAY);
  row[0] = 0;
  const idat = deflateSync(Buffer.concat(Array.from({ length: h }, () => row)));
  return Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), chunk("IHDR", ihdr), chunk("IDAT", idat), chunk("IEND", Buffer.alloc(0))]);
}

/** RGB shown at an offset from the center of the canvas, in screen pixels (image and overlays). */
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

async function menu(page: Page, top: string, item: string) {
  await page.getByRole("menuitem", { name: top, exact: true }).click();
  await page.getByRole("menuitem", { name: item }).click();
}

const history = (page: Page) => page.getByRole("list", { name: "History states" });
const reddish = ([r, g, b]: [number, number, number]) => r - g > 40 && Math.abs(g - b) <= 6;
const plainGray = ([r, g, b]: [number, number, number]) => Math.abs(r - GRAY) <= 6 && Math.abs(g - GRAY) <= 6 && Math.abs(b - GRAY) <= 6;

test("selections saved as alpha channels load back and are edited in Quick Mask", async ({ page }) => {
  const chooser = page.waitForEvent("filechooser");
  await page.keyboard.press("Control+o");
  await (await chooser).setFiles({ name: "gray.png", mimeType: "image/png", buffer: grayPng(400, 300) });
  await expect(page.getByRole("tab", { name: /gray\.png/ })).toBeVisible();

  // Select ▸ Save Selection… into a named channel.
  await page.keyboard.press("m");
  await drag(page, [-70, -70], [70, 70]);
  await menu(page, "Select", "Save Selection…");
  const save = page.getByRole("dialog", { name: "Save Selection" });
  await save.getByRole("textbox", { name: "Name" }).fill("Logo");
  await save.getByRole("button", { name: "OK" }).click();
  await expect(history(page).getByRole("button", { name: "Save Selection" })).toBeVisible();
  await menu(page, "Window", "Channels");
  const channels = page.getByRole("list", { name: "Channels" });
  await expect(channels.getByText("Logo")).toBeVisible();

  // Select ▸ Load Selection… brings it back after Deselect.
  await page.keyboard.press("Control+d");
  await menu(page, "Select", "Load Selection…");
  const load = page.getByRole("dialog", { name: "Load Selection" });
  await expect(load.getByRole("combobox", { name: "Channel" })).toHaveValue(/^c:/);
  await load.getByRole("button", { name: "OK" }).click();
  await expect(history(page).getByRole("button", { name: "Load Selection" })).toBeVisible();

  // Quick Mask: masked areas are tinted red, the selection is not.
  await page.keyboard.press("q");
  await expect(page.getByRole("button", { name: "Quick Mask" })).toHaveAttribute("aria-pressed", "true");
  await expect.poll(async () => reddish(await shown(page, 150, 0)), { message: "outside the selection is tinted" }).toBe(true);
  expect(plainGray(await shown(page))).toBe(true);

  // Painting black in Quick Mask removes the center from the selection.
  await page.keyboard.press("d");
  await page.keyboard.press("b");
  await drag(page, [-3, 0], [3, 0]);
  await expect(history(page).getByRole("button", { name: "Brush Tool" })).toBeVisible();
  await expect.poll(async () => reddish(await shown(page)), { message: "the painted center is masked" }).toBe(true);
  // The image itself is untouched.
  await page.keyboard.press("q");
  await expect.poll(async () => plainGray(await shown(page)), { message: "leaving Quick Mask removes the tint" }).toBe(true);

  // Clicking the channel shows it alone, in grayscale: white where saved.
  await channels.getByText("Logo").click();
  await expect.poll(async () => (await shown(page))[0], { message: "the channel is white in the saved area" }).toBeGreaterThan(245);
  await expect.poll(async () => (await shown(page, 150, 0))[0], { message: "and black outside" }).toBeLessThan(10);
  await channels.getByText("RGB", { exact: true }).click();
  await expect.poll(async () => plainGray(await shown(page)), { message: "the image is shown again" }).toBe(true);
});
