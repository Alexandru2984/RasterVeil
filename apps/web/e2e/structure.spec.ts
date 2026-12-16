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

async function menu(page: Page, top: string, ...items: string[]) {
  await page.getByRole("menuitem", { name: top, exact: true }).click();
  for (const item of items) await page.getByRole("menuitem", { name: item, exact: true }).click();
}

async function click(page: Page, at: [number, number]) {
  const box = await page.getByTestId("viewport").boundingBox();
  if (!box) throw new Error("no viewport");
  await page.mouse.click(box.x + box.width / 2 + at[0], box.y + box.height / 2 + at[1]);
}

const history = (page: Page) => page.getByRole("list", { name: "History states" });
/** The current history state is `name`. */
const lastStep = (page: Page, name: string) => expect(history(page).locator('button[aria-current="step"]')).toHaveText(name);
const plainGray = ([r, g, b]: [number, number, number]) => Math.abs(r - GRAY) <= 6 && Math.abs(g - GRAY) <= 6 && Math.abs(b - GRAY) <= 6;

test("paths are drawn, edited, filled, saved and used as vector masks", async ({ page }) => {
  const chooser = page.waitForEvent("filechooser");
  await page.keyboard.press("Control+o");
  await (await chooser).setFiles({ name: "gray.png", mimeType: "image/png", buffer: grayPng(400, 300) });
  await expect(page.getByRole("tab", { name: /gray\.png/ })).toBeVisible();
  await menu(page, "Window", "Paths");
  const paths = page.getByRole("list", { name: "Paths" });

  // The Pen in Path mode draws a closed square into a new work path.
  await page.keyboard.press("p");
  await page.getByRole("radiogroup", { name: "Pen mode" }).getByRole("radio", { name: "Path" }).click();
  for (const p of [
    [-60, -60],
    [60, -60],
    [60, 60],
    [-60, 60],
    [-60, -60],
  ] as [number, number][])
    await click(page, p);
  await lastStep(page, "Work Path");
  await expect(paths.getByText("Work Path")).toBeVisible();

  // Path Selection moves the whole subpath 40 px to the right.
  await page.keyboard.press("a");
  await drag(page, [60, 0], [100, 0]);
  await lastStep(page, "Edit Path");

  // Fill path with the foreground color (black) paints the moved square.
  await page.keyboard.press("d");
  await page.getByRole("button", { name: /^Fill path with foreground color/ }).click();
  await lastStep(page, "Fill Path");
  await expect.poll(async () => (await shown(page, 40, 0))[0], { message: "the moved square is filled" }).toBeLessThan(10);
  await expect.poll(async () => plainGray(await shown(page, -45, 0))).toBe(true);

  // Double-clicking the work path saves it.
  await paths.getByText("Work Path").dblclick();
  const save = page.getByRole("dialog", { name: "Save Path" });
  await expect(save.getByRole("textbox", { name: "Name" })).toHaveValue("Path 1");
  await save.getByRole("button", { name: "OK" }).click();
  await lastStep(page, "Save Path");
  await expect(paths.getByText("Path 1")).toBeVisible();

  // A copy of the layer with the square filled white over the black one.
  await page.keyboard.press("Control+j");
  await lastStep(page, "Layer via Copy");
  await page.keyboard.press("x");
  await page.getByRole("button", { name: /^Fill path with foreground color/ }).click();
  await lastStep(page, "Fill Path");
  await expect.poll(async () => (await shown(page, 40, 0))[0], { message: "the copy is white in the square" }).toBeGreaterThan(245);

  // Layer ▸ Vector Mask ▸ Hide All hides the copy: the black square shows again.
  await menu(page, "Layer", "Vector Mask", "Hide All");
  await lastStep(page, "Add Vector Mask");
  await expect.poll(async () => (await shown(page, 40, 0))[0], { message: "the vector mask hides the copy" }).toBeLessThan(10);
  // Inverted in Properties, it reveals everything.
  const props = page.locator('[data-panel="properties"]');
  await props.getByRole("checkbox", { name: "Invert" }).check();
  await expect.poll(async () => (await shown(page, 40, 0))[0], { message: "the inverted mask reveals the copy" }).toBeGreaterThan(245);
  await menu(page, "Layer", "Rasterize Vector Mask");
  await lastStep(page, "Rasterize Vector Mask");
  await expect.poll(async () => (await shown(page, 40, 0))[0], { message: "the rasterized mask still reveals the copy" }).toBeGreaterThan(245);

  // Make Work Path from a selection, undone with the history.
  await page.keyboard.press("m");
  await drag(page, [-150, -100], [-90, -40]);
  await page.getByRole("button", { name: /^Make work path from selection/ }).click();
  await lastStep(page, "Make Work Path");
  await expect(paths.getByText("Work Path")).toBeVisible();
  await page.keyboard.press("Control+z");
  await expect(paths.getByText("Work Path")).toBeHidden();
  await expect(paths.getByText("Path 1")).toBeVisible();
});

test("Align and Distribute move layers by their content", async ({ page }) => {
  const chooser = page.waitForEvent("filechooser");
  await page.keyboard.press("Control+o");
  await (await chooser).setFiles({ name: "gray.png", mimeType: "image/png", buffer: grayPng(400, 300) });
  await expect(page.getByRole("tab", { name: /gray\.png/ })).toBeVisible();
  // A black square on one layer and a white one on another.
  await page.keyboard.press("d");
  for (const [from, to, key] of [
    [[-150, -100], [-110, -60], null],
    [[100, 50], [140, 90], "x"],
  ] as [[number, number], [number, number], string | null][]) {
    await page.keyboard.press("Control+Shift+n");
    await page.keyboard.press("m");
    await drag(page, from, to);
    if (key) await page.keyboard.press(key);
    await page.keyboard.press("Alt+Backspace");
    await lastStep(page, "Fill");
    await page.keyboard.press("Control+d");
  }
  await expect.poll(async () => (await shown(page, 120, 70))[0]).toBeGreaterThan(245);
  // Both layers selected: Shift-click the first one.
  const layers = page.getByRole("tree", { name: "Layers" });
  await layers.getByText("Layer 1", { exact: true }).click({ modifiers: ["Shift"] });
  await page.keyboard.press("v");
  await page.getByRole("button", { name: "Align Top Edges" }).click();
  await lastStep(page, "Align Layers");
  // The white square moved up to the black one's top edge.
  await expect.poll(async () => (await shown(page, 120, -80))[0], { message: "the white square is aligned" }).toBeGreaterThan(245);
  await expect.poll(async () => plainGray(await shown(page, 120, 70))).toBe(true);
  // Distribute needs three layers.
  await expect(page.getByRole("button", { name: "Distribute Left Edges" })).toBeDisabled();
  await page.keyboard.press("Control+z");
  await expect.poll(async () => (await shown(page, 120, 70))[0], { message: "undo moves it back" }).toBeGreaterThan(245);
});

test("layer comps record and restore visibility and position", async ({ page }) => {
  const chooser = page.waitForEvent("filechooser");
  await page.keyboard.press("Control+o");
  await (await chooser).setFiles({ name: "gray.png", mimeType: "image/png", buffer: grayPng(400, 300) });
  await expect(page.getByRole("tab", { name: /gray\.png/ })).toBeVisible();
  // A white square on a new layer.
  await page.keyboard.press("Control+Shift+n");
  await page.keyboard.press("m");
  await drag(page, [100, 50], [140, 90]);
  await page.keyboard.press("d");
  await page.keyboard.press("x");
  await page.keyboard.press("Alt+Backspace");
  await lastStep(page, "Fill");
  await page.keyboard.press("Control+d");

  await menu(page, "Window", "Layer Comps");
  const comps = page.getByRole("list", { name: "Layer comps" });
  await page.getByRole("button", { name: "New layer comp" }).click();
  const dlg = page.getByRole("dialog", { name: "New Layer Comp" });
  await dlg.getByRole("textbox", { name: "Name" }).fill("Shown");
  await dlg.getByRole("button", { name: "OK" }).click();
  await lastStep(page, "New Layer Comp");
  await expect(comps.getByText("Shown")).toBeVisible();

  // Move the layer to the canvas's left edge, then hide it.
  await page.keyboard.press("v");
  await page.getByRole("checkbox", { name: "Align to canvas" }).check();
  await page.getByRole("button", { name: "Align Left Edges" }).click();
  await lastStep(page, "Align Layers");
  await page.getByRole("tree", { name: "Layers" }).getByRole("button", { name: "Hide layer" }).first().click();
  await expect.poll(async () => plainGray(await shown(page, 120, 70)), { message: "the square moved away" }).toBe(true);

  // Applying the comp shows the layer again where it was.
  await page.getByRole("button", { name: "Apply Shown" }).click();
  await lastStep(page, "Apply Layer Comp");
  await expect(page.getByRole("button", { name: "Apply Shown" })).toHaveAttribute("aria-pressed", "true");
  await expect.poll(async () => (await shown(page, 120, 70))[0], { message: "the comp restores the square" }).toBeGreaterThan(245);
  // Undo returns to the edited state and the comp is no longer marked as applied.
  await page.keyboard.press("Control+z");
  await expect(page.getByRole("button", { name: "Apply Shown" })).toHaveAttribute("aria-pressed", "false");
  await expect.poll(async () => plainGray(await shown(page, 120, 70)), { message: "undo hides it again" }).toBe(true);
});

/** Entries of a stored ZIP: names and data (the app writes uncompressed entries). */
function unzipStored(buf: Buffer): { name: string; data: Buffer }[] {
  const out: { name: string; data: Buffer }[] = [];
  let p = 0;
  while (p + 30 <= buf.length && buf.readUInt32LE(p) === 0x04034b50) {
    const size = buf.readUInt32LE(p + 18);
    const n = buf.readUInt16LE(p + 26);
    const extra = buf.readUInt16LE(p + 28);
    const name = buf.subarray(p + 30, p + 30 + n).toString("utf8");
    const start = p + 30 + n + extra;
    out.push({ name, data: buf.subarray(start, start + size) });
    p = start + size;
  }
  return out;
}

test("artboards clip their content, are drawn with the Artboard tool and export one image each", async ({ page }) => {
  const chooser = page.waitForEvent("filechooser");
  await page.keyboard.press("Control+o");
  await (await chooser).setFiles({ name: "gray.png", mimeType: "image/png", buffer: grayPng(400, 300) });
  await expect(page.getByRole("tab", { name: /gray\.png/ })).toBeVisible();
  await expect.poll(async () => plainGray(await shown(page))).toBe(true);

  // A white 40 × 40 artboard around the canvas center.
  await menu(page, "Layer", "New", "Artboard…");
  const dlg = page.getByRole("dialog", { name: "New Artboard" });
  await dlg.getByRole("textbox", { name: "Name" }).fill("Center");
  for (const [field, v] of [
    ["Width", "40"],
    ["Height", "40"],
    ["X", "180"],
    ["Y", "130"],
  ] as const) {
    const input = dlg.getByRole("textbox", { name: `Artboard ${field}` });
    await input.fill(v);
    await input.press("Tab");
  }
  await dlg.getByRole("button", { name: "OK" }).click();
  await lastStep(page, "New Artboard");
  await expect.poll(async () => (await shown(page))[0], { message: "the artboard's white background" }).toBeGreaterThan(245);
  await expect(page.getByRole("tree", { name: "Layers" }).getByText("Center")).toBeVisible();

  // The Artboard tool draws a second one (Shift+V cycles from Move).
  await page.keyboard.press("v");
  await page.keyboard.press("Shift+v");
  await drag(page, [-150, -110], [-90, -60]);
  await lastStep(page, "New Artboard");
  await expect(page.getByRole("tree", { name: "Layers" }).getByText("Artboard 1")).toBeVisible();

  // Artboards to Files: a ZIP with one PNG per artboard, cropped to it.
  await menu(page, "File", "Artboards to Files…");
  const exp = page.getByRole("dialog", { name: "Export Artboards to Files" });
  const download = page.waitForEvent("download");
  await exp.getByRole("button", { name: "Export" }).click();
  const file = await download;
  expect(file.suggestedFilename()).toBe("gray-artboards.zip");
  const path = await file.path();
  const entries = unzipStored(await import("node:fs/promises").then((fs) => fs.readFile(path)));
  expect(entries.map((e) => e.name).sort()).toEqual(["Artboard 1.png", "Center.png"]);
  const center = entries.find((e) => e.name === "Center.png")!.data;
  expect([center.readUInt32BE(16), center.readUInt32BE(20)]).toEqual([40, 40]);

  // Convert to Group drops the clip and the background; undo restores them.
  await page.getByRole("tree", { name: "Layers" }).getByText("Center").click();
  await menu(page, "Layer", "Convert Artboard to Group");
  await lastStep(page, "Convert to Group");
  await expect.poll(async () => plainGray(await shown(page)), { message: "no background once a group" }).toBe(true);
  await page.keyboard.press("Control+z");
  await expect.poll(async () => (await shown(page))[0], { message: "undo brings the artboard back" }).toBeGreaterThan(245);
});
