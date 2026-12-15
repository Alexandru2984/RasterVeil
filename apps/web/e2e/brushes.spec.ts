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

/** A Photoshop 6-era (version 2) ABR file: one computed brush, which is skipped, and one sampled 16 × 16 star. */
function abrV2(): Buffer {
  const u16 = (v: number) => Buffer.from([v >> 8, v & 255]);
  const u32 = (v: number) => {
    const b = Buffer.alloc(4);
    b.writeUInt32BE(v);
    return b;
  };
  const name = "Star\0";
  const utf16 = Buffer.alloc(name.length * 2);
  for (let i = 0; i < name.length; i++) utf16.writeUInt16BE(name.charCodeAt(i), i * 2);
  const tip = Buffer.alloc(256);
  for (let y = 0; y < 16; y++) for (let x = 0; x < 16; x++) tip[y * 16 + x] = Math.abs(x - 7.5) + Math.abs(y - 7.5) < 7 ? 255 : 0;
  const body = Buffer.concat([u32(0), u16(25), u32(name.length), utf16, Buffer.from([1]), Buffer.alloc(8), u32(0), u32(0), u32(16), u32(16), u16(8), Buffer.from([0]), tip]);
  const computed = Buffer.alloc(14);
  return Buffer.concat([u16(2), u16(2), u16(1), u32(computed.length), computed, u16(2), u32(body.length), body]);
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

/** Waits for the `n`-th history state named `name` (states repeat). */
async function expectState(page: Page, name: string, n = 1) {
  await expect(history(page).getByRole("button", { name, exact: true })).toHaveCount(n);
}

/** Selects a tool through its key, cycling its group with Shift. */
async function pick(page: Page, key: string, label: string) {
  await page.keyboard.press(key);
  const button = page.getByRole("button", {
    name: label,
    exact: true,
    pressed: true,
  });
  for (let i = 0; i < 5 && !(await button.isVisible()); i++) await page.keyboard.press(`Shift+${key}`);
  await expect(button).toBeVisible();
}

async function center(page: Page): Promise<[number, number]> {
  const box = await page.getByTestId("render-canvas").boundingBox();
  if (!box) throw new Error("no render canvas");
  return [box.x + box.width / 2, box.y + box.height / 2];
}

async function drag(page: Page, from: [number, number], to: [number, number]) {
  const [cx, cy] = await center(page);
  await page.mouse.move(cx + from[0], cy + from[1]);
  await page.mouse.down();
  for (let i = 1; i <= 12; i++) await page.mouse.move(cx + from[0] + ((to[0] - from[0]) * i) / 12, cy + from[1] + ((to[1] - from[1]) * i) / 12);
  await page.mouse.up();
}

/** RGB of the screen pixels in a `w` × `h` box whose top left is `dx`, `dy` CSS pixels from the canvas center. */
async function shownBox(page: Page, dx: number, dy: number, w: number, h: number): Promise<[number, number, number][]> {
  const [cx, cy] = await center(page);
  const shot = await page.screenshot({
    clip: {
      x: Math.round(cx + dx),
      y: Math.round(cy + dy),
      width: w,
      height: h,
    },
  });
  return page.evaluate(async (b64) => {
    const bytes = Uint8Array.from(atob(b64), (ch) => ch.charCodeAt(0));
    const bmp = await createImageBitmap(new Blob([bytes], { type: "image/png" }));
    const c = new OffscreenCanvas(bmp.width, bmp.height);
    const g = c.getContext("2d")!;
    g.drawImage(bmp, 0, 0);
    const d = g.getImageData(0, 0, bmp.width, bmp.height).data;
    const out: [number, number, number][] = [];
    for (let i = 0; i < d.length; i += 4) out.push([d[i]!, d[i + 1]!, d[i + 2]!]);
    return out;
  }, shot.toString("base64"));
}

const shown = async (page: Page, dx: number, dy: number) => (await shownBox(page, dx, dy, 1, 1))[0]!;
const gray = (p: [number, number, number]) => (p[0] + p[1] + p[2]) / 3;

test("brush presets, sampled tips and the Brush Settings sections", async ({ page }) => {
  await open(page, "white.png", () => [255, 255, 255]);
  await menu(page, "Window", "Brushes");
  const presets = page.getByRole("list", { name: "Brush presets" });
  // The generated Spatter tip: picking it with the Move tool selects the Brush.
  await presets.getByRole("button", { name: /^Spatter/ }).click();
  await expect(page.getByRole("button", { name: "Brush", exact: true, pressed: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "Brush tip" })).toContainText("Spatter");
  await drag(page, [-120, -60], [120, -60]);
  await expectState(page, "Brush Tool");
  await expect.poll(async () => (await shownBox(page, -100, -90, 200, 60)).filter((p) => gray(p) < 128).length, { message: "the spatter stroke painted" }).toBeGreaterThan(40);

  // A hard round tip with a grain texture paints uneven black.
  await presets.getByRole("button", { name: /^Hard Round 30$/ }).click();
  await page.keyboard.press("F5");
  const settings = page.getByRole("list", { name: "Brush settings sections" });
  await settings.getByRole("button", { name: "Texture", exact: true }).click();
  await page.getByRole("button", { name: "Texture pattern" }).click();
  await page.getByRole("button", { name: "Grain", exact: true }).click();
  await expect(settings.getByRole("checkbox", { name: "Use Texture" })).toBeChecked();
  await drag(page, [-120, 40], [120, 40]);
  await expectState(page, "Brush Tool", 2);
  await expect
    .poll(
      async () => {
        const row = (await shownBox(page, -60, 40, 120, 1)).map(gray);
        return Math.max(...row) - Math.min(...row);
      },
      { message: "the textured stroke varies" },
    )
    .toBeGreaterThan(40);

  // Scattering with a count paints several dabs per spacing step.
  await settings.getByRole("checkbox", { name: "Use Texture" }).uncheck();
  await settings.getByRole("button", { name: "Scattering", exact: true }).click();
  await page.getByRole("textbox", { name: "Scatter" }).fill("300");
  await page.getByRole("textbox", { name: "Scatter" }).press("Enter");
  await expect(settings.getByRole("checkbox", { name: "Use Scattering" })).toBeChecked();
  await drag(page, [-120, 90], [120, 90]);
  await expectState(page, "Brush Tool", 3);
});

test("Define Brush Preset, Define Pattern, pattern fills and the Pattern Stamp", async ({ page }) => {
  // White with black dots every 20 px.
  await open(page, "dots.png", (x, y) => (((x % 20) - 10) ** 2 + ((y % 20) - 10) ** 2 < 25 ? [0, 0, 0] : [255, 255, 255]));
  await page.keyboard.press("m");
  await drag(page, [-30, -30], [30, 30]);
  await menu(page, "Edit", "Define Brush Preset…");
  const brushDlg = page.getByRole("dialog", { name: "Brush Name" });
  await brushDlg.getByRole("textbox", { name: "Name" }).fill("Dot Grid");
  await brushDlg.getByRole("button", { name: "OK" }).click();
  await expect(brushDlg).toBeHidden();
  await menu(page, "Edit", "Define Pattern…");
  const patDlg = page.getByRole("dialog", { name: "Pattern Name" });
  await patDlg.getByRole("textbox", { name: "Name" }).fill("Dots");
  await patDlg.getByRole("button", { name: "OK" }).click();
  await expect(patDlg).toBeHidden();
  await page.keyboard.press("Control+d");

  // Fill the canvas with white, then with the pattern.
  await page.keyboard.press("d");
  await page.keyboard.press("x");
  await page.keyboard.press("Alt+Backspace");
  await expectState(page, "Fill");
  await expect
    .poll(async () => gray(await shown(page, 0, 0)), {
      message: "the canvas is white",
    })
    .toBeGreaterThan(250);
  await page.getByRole("menuitem", { name: "Edit", exact: true }).click();
  await page.getByRole("menuitem", { name: /^Fill…/ }).click();
  const fill = page.getByRole("dialog", { name: /^Fill/ });
  await fill.getByRole("combobox", { name: "Contents" }).selectOption("pattern");
  await fill.getByRole("button", { name: "Pattern" }).click();
  await page.getByRole("button", { name: "Dots", exact: true }).click();
  await fill.getByRole("button", { name: "OK" }).click();
  await expectState(page, "Fill", 2);
  await expect.poll(async () => (await shownBox(page, -40, -40, 80, 80)).filter((p) => gray(p) < 100).length, { message: "the pattern fill shows dots" }).toBeGreaterThan(20);

  // Back to white, then stamp the pattern.
  await page.keyboard.press("Alt+Backspace");
  await expectState(page, "Fill", 3);
  await pick(page, "s", "Pattern Stamp");
  await page.getByRole("button", { name: "Pattern", exact: true }).click();
  await page.getByRole("button", { name: "Dots", exact: true }).click();
  await drag(page, [-100, 0], [100, 0]);
  await expectState(page, "Pattern Stamp");
  await expect.poll(async () => (await shownBox(page, -80, -10, 160, 20)).filter((p) => gray(p) < 100).length, { message: "the stamp painted dots" }).toBeGreaterThan(10);

  // The defined brush is a preset with its sampled tip (presets apply to the active painting tool).
  await pick(page, "b", "Brush");
  await menu(page, "Window", "Brushes");
  await page
    .getByRole("list", { name: "Brush presets" })
    .getByRole("button", { name: /^Dot Grid/ })
    .click();
  await expect(page.getByRole("button", { name: "Brush tip" })).toContainText("Dot Grid");
  await drag(page, [-100, 60], [100, 60]);
  await expectState(page, "Brush Tool");
});

test("importing an ABR file adds its sampled brushes", async ({ page }) => {
  await open(page, "white.png", () => [255, 255, 255]);
  await menu(page, "Window", "Brushes");
  const chooser = page.waitForEvent("filechooser");
  await page.getByRole("button", { name: "Import Brushes… (ABR)" }).click();
  await (
    await chooser
  ).setFiles({
    name: "stars.abr",
    mimeType: "application/octet-stream",
    buffer: abrV2(),
  });
  await expect(page.getByText("Imported 1 brush from stars.abr.")).toBeVisible();
  await page
    .getByRole("list", { name: "Brush presets" })
    .getByRole("button", { name: /^Star 16$/ })
    .click();
  await expect(page.getByRole("button", { name: "Brush tip" })).toContainText("Star");
  await drag(page, [-80, 0], [80, 0]);
  await expectState(page, "Brush Tool");
  await expect.poll(async () => gray(await shown(page, 0, 0))).toBeLessThan(128);
});

test("Pencil, Mixer, Color Replacement, Background and Magic Eraser, History Brush", async ({ page }) => {
  // Red on the left, blue on the right.
  await open(page, "halves.png", (x) => (x < 160 ? [220, 30, 30] : [30, 30, 220]));

  await page.keyboard.press("Control+Shift+u");
  await expectState(page, "Desaturate");
  await expect
    .poll(
      async () => {
        const [r, , b] = await shown(page, -80, -60);
        return Math.abs(r - b);
      },
      { message: "Desaturate removed the red" },
    )
    .toBeLessThan(10);
  await pick(page, "y", "History Brush");
  await drag(page, [-120, -60], [-40, -60]);
  await expectState(page, "History Brush");
  await expect
    .poll(
      async () => {
        const [r, , b] = await shown(page, -80, -60);
        return r - b;
      },
      { message: "the history brush restored the red" },
    )
    .toBeGreaterThan(100);
  await page.keyboard.press("Control+z");
  await page.keyboard.press("Control+z");

  await pick(page, "b", "Pencil");
  await drag(page, [-120, -80], [120, -80]);
  await expectState(page, "Pencil");

  await pick(page, "b", "Mixer Brush");
  await drag(page, [-60, -30], [60, -30]);
  await expectState(page, "Mixer Brush");

  await pick(page, "b", "Color Replacement");
  await drag(page, [-120, 0], [-40, 0]);
  await expectState(page, "Color Replacement");

  await pick(page, "e", "Background Eraser");
  await drag(page, [-120, 40], [-40, 40]);
  await expectState(page, "Background Eraser");
  // Erased to transparency: the checkerboard shows instead of red.
  await expect
    .poll(async () => (await shown(page, -80, 40))[1], {
      message: "the background eraser erased the red",
    })
    .toBeGreaterThan(150);

  await pick(page, "e", "Magic Eraser");
  const [cx, cy] = await center(page);
  await page.mouse.click(cx + 80, cy + 80);
  await expectState(page, "Magic Eraser");
  await expect
    .poll(async () => (await shown(page, 100, 100))[1], {
      message: "the magic eraser erased the blue",
    })
    .toBeGreaterThan(150);
});
