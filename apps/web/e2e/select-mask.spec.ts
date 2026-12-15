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

const W = 400;
const H = 300;

/** An 8-bit RGB PNG: an orange rectangle (100–300 × 75–225) on teal. */
function objectPng(): Buffer {
  const chunk = (type: string, body: Buffer) => {
    const typed = Buffer.concat([Buffer.from(type, "ascii"), body]);
    const len = Buffer.alloc(4);
    len.writeUInt32BE(body.length);
    const crc = Buffer.alloc(4);
    crc.writeUInt32BE(crc32(typed));
    return Buffer.concat([len, typed, crc]);
  };
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(W, 0);
  ihdr.writeUInt32BE(H, 4);
  ihdr[8] = 8;
  ihdr[9] = 2;
  const rows: Buffer[] = [];
  for (let y = 0; y < H; y++) {
    const row = Buffer.alloc(1 + W * 3);
    for (let x = 0; x < W; x++) {
      const inside = x >= 100 && x < 300 && y >= 75 && y < 225;
      row.set(inside ? [230, 140, 50] : [40, 128, 140], 1 + x * 3);
    }
    rows.push(row);
  }
  return Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), chunk("IHDR", ihdr), chunk("IDAT", deflateSync(Buffer.concat(rows))), chunk("IEND", Buffer.alloc(0))]);
}

/** RGB shown at an offset (in document pixels at 100 %) from the canvas center. */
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
  const box = await page.getByTestId("render-canvas").boundingBox();
  if (!box) throw new Error("no render canvas");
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
const near = (c: [number, number, number], want: [number, number, number], tol = 12) => c.every((v, i) => Math.abs(v - (want[i] ?? 0)) <= tol);
const ORANGE: [number, number, number] = [230, 140, 50];
// A point on the teal background, and one inside the rectangle near its edge.
const OUTSIDE: [number, number] = [-170, 0];
const INSIDE: [number, number] = [-90, 60];

test("Quick Selection grows into the object and Select and Mask outputs it", async ({ page }) => {
  const chooser = page.waitForEvent("filechooser");
  await page.keyboard.press("Control+o");
  await (await chooser).setFiles({ name: "object.png", mimeType: "image/png", buffer: objectPng() });
  await expect(page.getByRole("tab", { name: /object\.png/ })).toBeVisible();
  await page.keyboard.press("Control+1");

  // W selects Quick Selection; a short stroke selects the whole rectangle.
  await page.keyboard.press("w");
  await expect(page.getByRole("checkbox", { name: "Auto-Enhance" })).toBeVisible();
  await drag(page, [-10, 0], [10, 0]);
  await expect(history(page).getByRole("button", { name: "Quick Selection" })).toBeVisible();
  // The tool continues in Add mode after a new selection.
  await expect(page.getByRole("radio", { name: "Add" })).toBeChecked();

  // Select and Mask: "On Black" hides the unselected background.
  // The selection tools' options offer it too; open it from the Select menu.
  await expect(page.getByRole("button", { name: "Select and Mask…" })).toBeEnabled();
  await menu(page, "Select", "Select and Mask…");
  const dialog = page.getByRole("dialog", { name: "Select and Mask" });
  await dialog.getByRole("combobox", { name: "View" }).selectOption("on-black");
  await expect.poll(async () => near(await shown(page, ...OUTSIDE), [0, 0, 0]), { message: "the background is black" }).toBe(true);
  await expect.poll(async () => near(await shown(page, ...INSIDE), ORANGE), { message: "the selected object shows" }).toBe(true);
  await dialog.getByRole("combobox", { name: "View" }).selectOption("on-white");
  await expect.poll(async () => near(await shown(page, ...OUTSIDE), [255, 255, 255]), { message: "the background is white" }).toBe(true);

  // Output to a new layer with a mask; the source layer is hidden.
  await dialog.getByRole("combobox", { name: "Output To" }).selectOption("new-layer-with-mask");
  await dialog.getByRole("button", { name: "OK" }).click();
  await expect(history(page).getByRole("button", { name: "Select and Mask" })).toBeVisible();
  await expect(page.getByRole("tree", { name: "Layers" }).getByText(/ copy$/)).toBeVisible();
  // Only the object remains visible: the background shows the transparency grid, not teal.
  await expect.poll(async () => near(await shown(page, ...OUTSIDE), [40, 128, 140], 20), { message: "the background is masked out" }).toBe(false);
  expect(near(await shown(page, ...INSIDE), ORANGE)).toBe(true);
  // The view mode overlay is gone with the dialog.
  await expect(page.getByRole("dialog", { name: "Select and Mask" })).toHaveCount(0);
});
