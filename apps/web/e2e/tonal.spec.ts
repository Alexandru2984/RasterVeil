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

/** Low contrast (60–190) with a green checkerboard. */
const lowContrast = (x: number, y: number): [number, number, number] => [60 + Math.round((x / 320) * 130), (Math.floor(x / 40) + Math.floor(y / 40)) % 2 ? 160 : 90, 60 + Math.round((y / 240) * 130)];

async function open(page: Page, name: string, f: (x: number, y: number) => [number, number, number]) {
  const chooser = page.waitForEvent("filechooser");
  await page.keyboard.press("Control+o");
  await (await chooser).setFiles({ name, mimeType: "image/png", buffer: png(320, 240, f) });
  await expect(page.getByRole("tab", { name: new RegExp(name.replace(".", "\\.")) })).toBeVisible();
}

const history = (page: Page) => page.getByRole("list", { name: "History states" });

async function expectState(page: Page, name: string) {
  await expect(history(page).getByRole("button", { name, exact: true })).toBeVisible();
}

async function menu(page: Page, ...path: string[]) {
  for (const [i, label] of path.entries()) await page.getByRole("menuitem", { name: label, exact: i < path.length - 1 }).click();
}

/** RGB shown `dx`, `dy` CSS pixels from the canvas center. */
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

async function clickCanvas(page: Page, dx: number, dy: number, modifier?: "Shift" | "Alt") {
  const box = await page.getByTestId("render-canvas").boundingBox();
  if (!box) throw new Error("no render canvas");
  if (modifier) await page.keyboard.down(modifier);
  await page.mouse.click(box.x + box.width / 2 + dx, box.y + box.height / 2 + dy);
  if (modifier) await page.keyboard.up(modifier);
}

test("Auto Tone, Auto Contrast, Auto Color, Desaturate and Equalize", async ({ page }) => {
  await open(page, "low.png", lowContrast);
  // Red runs from 60 on the left to 190 on the right.
  const spread = async () => (await shown(page, 100, 0))[0] - (await shown(page, -100, 0))[0];
  // WebKit can take a screenshot before the canvas has painted.
  await expect.poll(spread).toBeGreaterThan(0);
  const before = await spread();

  await page.keyboard.press("Control+Shift+l");
  await expectState(page, "Auto Tone");
  await expect.poll(spread).toBeGreaterThan(before * 1.5);
  await page.keyboard.press("Control+z");

  await menu(page, "Image", "Auto Contrast");
  await expectState(page, "Auto Contrast");
  await page.keyboard.press("Control+z");
  await page.keyboard.press("Control+Shift+b");
  await expectState(page, "Auto Color");
  await page.keyboard.press("Control+z");

  await page.keyboard.press("Control+Shift+u");
  await expectState(page, "Desaturate");
  const chroma = async () => {
    const rgb = await shown(page);
    return Math.max(...rgb) - Math.min(...rgb);
  };
  await expect.poll(chroma).toBeLessThanOrEqual(2);
  await page.keyboard.press("Control+z");

  await menu(page, "Image", "Adjustments", "Equalize");
  await expectState(page, "Equalize");
  await page.keyboard.press("Control+z");
  // With a selection, Equalize asks what to change.
  await page.keyboard.press("Control+a");
  await menu(page, "Image", "Adjustments", "Equalize");
  const dlg = page.getByRole("dialog", { name: "Equalize" });
  await dlg.getByRole("radio", { name: "Equalize entire image based on selected area" }).check();
  await dlg.getByRole("button", { name: "OK" }).click();
  await expectState(page, "Equalize");
});

test("the Auto button of Levels measures the layer", async ({ page }) => {
  await open(page, "low.png", lowContrast);
  await menu(page, "Image", "Adjustments", "Levels…");
  const dlg = page.getByRole("dialog", { name: "Levels" });
  await expect(dlg.getByRole("button", { name: "OK" })).toBeEnabled();
  await dlg.getByRole("combobox", { name: "Auto algorithm" }).selectOption("contrast");
  await dlg.getByRole("button", { name: "Auto", exact: true }).click();
  // The darkest value of all channels is 60.
  await expect(dlg.getByRole("textbox", { name: "Input black" })).toHaveValue("60");
  await expect(dlg.getByRole("textbox", { name: "Input white" })).toHaveValue("190");
  await dlg.getByRole("button", { name: "OK" }).click();
  await expectState(page, "Levels");
});

test("Replace Color samples colors on the canvas", async ({ page }) => {
  await open(page, "low.png", lowContrast);
  await menu(page, "Image", "Adjustments", "Replace Color…");
  const dlg = page.getByRole("dialog", { name: "Replace Color" });
  await expect(dlg.getByRole("button", { name: "OK" })).toBeEnabled();
  const colors = dlg.getByRole("list", { name: "Selected colors" }).getByRole("listitem");
  await expect(colors).toHaveCount(1);
  await clickCanvas(page, -60, -40);
  await expect(colors).toHaveCount(1);
  await clickCanvas(page, 60, 40, "Shift");
  await expect(colors).toHaveCount(2);
  await clickCanvas(page, 60, 40, "Alt");
  await expect(colors).toHaveCount(1);
  const hue = dlg.getByRole("textbox", { name: "Hue" });
  await hue.fill("120");
  await hue.press("Enter");
  await dlg.getByRole("button", { name: "OK" }).click();
  await expectState(page, "Replace Color");
});

test("Match Color takes the colors of another document", async ({ page }) => {
  await open(page, "warm.png", (x, y) => [170 + Math.round((x / 320) * 60), 110 + Math.round((y / 240) * 40), 50]);
  await open(page, "cool.png", (x, y) => [50, 90 + Math.round((x / 320) * 40), 170 + Math.round((y / 240) * 60)]);
  // Blue minus red at the center, once the document is drawn.
  const coolness = async () => {
    const [r, , b] = await shown(page);
    return b - r;
  };
  await expect.poll(coolness).toBeGreaterThan(100);
  await menu(page, "Image", "Adjustments", "Match Color…");
  const dlg = page.getByRole("dialog", { name: "Match Color" });
  await dlg.getByRole("combobox", { name: "Source" }).selectOption({ label: "warm.png" });
  await expect(dlg.getByRole("combobox", { name: "Source layer" })).toBeVisible();
  await expect(dlg.getByRole("button", { name: "OK" })).toBeEnabled();
  await dlg.getByRole("button", { name: "OK" }).click();
  await expectState(page, "Match Color");
  await expect.poll(coolness).toBeLessThan(-50);
});

test("HDR Toning methods", async ({ page }) => {
  await open(page, "low.png", lowContrast);
  await menu(page, "Image", "Adjustments", "HDR Toning…");
  let dlg = page.getByRole("dialog", { name: "HDR Toning" });
  await expect(dlg.getByRole("textbox", { name: "Radius" })).toBeVisible();
  await dlg.getByRole("combobox", { name: "Method" }).selectOption("equalize-histogram");
  await expect(dlg.getByRole("textbox", { name: "Radius" })).toBeHidden();
  await dlg.getByRole("button", { name: "OK" }).click();
  await expectState(page, "HDR Toning");
  await page.keyboard.press("Control+z");

  await menu(page, "Image", "Adjustments", "HDR Toning…");
  dlg = page.getByRole("dialog", { name: "HDR Toning" });
  await dlg.getByRole("textbox", { name: "Detail" }).fill("150");
  await dlg.getByRole("textbox", { name: "Detail" }).press("Enter");
  await expect(dlg.getByRole("button", { name: "OK" })).toBeEnabled();
  await dlg.getByRole("button", { name: "OK" }).click();
  await expectState(page, "HDR Toning");
});

test("Color Range selects the sampled color", async ({ page }) => {
  await open(page, "gray.png", () => [128, 128, 128]);
  await menu(page, "Select", "Color Range…");
  const dlg = page.getByRole("dialog", { name: "Color Range" });
  const hex = dlg.getByRole("textbox", { name: "Hex color" });
  await hex.fill("808080");
  await hex.press("Enter");
  await expect(dlg.getByRole("button", { name: "OK" })).toBeEnabled();
  await dlg.getByRole("button", { name: "OK" }).click();
  await expectState(page, "Color Range");
  await page.getByRole("menuitem", { name: "Select", exact: true }).click();
  await expect(page.getByRole("menuitem", { name: "Deselect" })).toBeEnabled();
});
