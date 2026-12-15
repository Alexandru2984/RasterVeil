import { expect, test, type Page } from "@playwright/test";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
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

/** An 8-bit RGB PNG of one flat gray. */
function grayPng(w: number, h: number, v: number): Buffer {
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
  const row = Buffer.alloc(1 + w * 3, v);
  row[0] = 0;
  const idat = deflateSync(Buffer.concat(Array.from({ length: h }, () => row)));
  return Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), chunk("IHDR", ihdr), chunk("IDAT", idat), chunk("IEND", Buffer.alloc(0))]);
}

/** Red channel shown at the center of the canvas. */
async function shownRed(page: Page): Promise<number> {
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

async function openPng(page: Page, name: string, v: number) {
  const chooser = page.waitForEvent("filechooser");
  await page.keyboard.press("Control+o");
  await (await chooser).setFiles({ name, mimeType: "image/png", buffer: grayPng(320, 240, v) });
  await expect(page.getByRole("tab", { name: new RegExp(name.replace(".", "\\.")) })).toBeVisible();
}

/** Entry names of a stored or deflated ZIP archive (from its central directory). */
function zipNames(buf: Buffer): string[] {
  const end = buf.lastIndexOf(Buffer.from([0x50, 0x4b, 0x05, 0x06]));
  const count = buf.readUInt16LE(end + 10);
  let at = buf.readUInt32LE(end + 16);
  const names: string[] = [];
  for (let i = 0; i < count; i++) {
    const n = buf.readUInt16LE(at + 28);
    const extra = buf.readUInt16LE(at + 30);
    const comment = buf.readUInt16LE(at + 32);
    names.push(buf.subarray(at + 46, at + 46 + n).toString("utf8"));
    at += 46 + n + extra + comment;
  }
  return names;
}

const history = (page: Page) => page.getByRole("list", { name: "History states" });

test("an action records commands, plays them on another image and runs as a batch", async ({ page }) => {
  await openPng(page, "first.png", 128);
  await page.getByRole("menuitem", { name: "Window" }).click();
  await page.getByRole("menuitem", { name: "Actions" }).click();
  const tree = page.getByRole("tree", { name: "Actions" });
  const controls = page.getByRole("toolbar", { name: "Actions controls" });
  await expect(tree.getByText("Default Actions")).toBeVisible();

  // A new set, and in it a new action that records Invert (through its
  // dialog) and a new layer.
  await controls.getByRole("button", { name: "Create new set" }).click();
  await page.getByRole("dialog", { name: "New Set" }).getByRole("button", { name: "OK" }).click();
  await expect(tree.getByRole("button", { name: "Set 1", exact: true })).toBeVisible();
  await controls.getByRole("button", { name: "Create new action" }).click();
  const create = page.getByRole("dialog", { name: "New Action" });
  await create.getByRole("textbox", { name: "Name" }).fill("Invert and layer");
  await create.getByRole("button", { name: "Record" }).click();
  await expect(tree.getByLabel("Recording")).toBeVisible();
  await page.getByRole("menuitem", { name: "Image" }).click();
  await page.getByRole("menuitem", { name: "Adjustments" }).click();
  await page.getByRole("menuitem", { name: "Invert…" }).click();
  await page.getByRole("dialog", { name: /Invert/ }).getByRole("button", { name: "OK" }).click();
  await expect(history(page).getByRole("button", { name: "Invert" })).toBeVisible();
  await page.keyboard.press("Control+Shift+n");
  await expect(history(page).getByRole("button", { name: "New Layer" })).toBeVisible();
  // Undo is not recorded.
  await page.keyboard.press("Control+z");
  await page.keyboard.press("Control+Shift+z");
  await controls.getByRole("button", { name: "Stop playing/recording" }).click();
  await expect(tree.getByLabel("Recording")).toHaveCount(0);
  const steps = tree.getByRole("treeitem", { level: 3 });
  await expect(steps).toHaveCount(2);
  await expect(steps.nth(0)).toContainText("Invert");
  await expect(steps.nth(1)).toContainText("New Layer");

  // Play on another image.
  await openPng(page, "second.png", 40);
  await expect.poll(() => shownRed(page)).toBeLessThan(50);
  await tree.getByRole("button", { name: "Invert and layer", exact: true }).click();
  await controls.getByRole("button", { name: "Play selection" }).click();
  await expect(history(page).getByRole("button", { name: "New Layer" })).toBeVisible();
  await expect(history(page).getByRole("button", { name: "Invert" })).toBeVisible();
  await expect.poll(() => shownRed(page), { message: "40 inverted is 215" }).toBeGreaterThan(205);

  // A step turned off is skipped.
  await steps.nth(1).getByRole("checkbox").uncheck();
  await openPng(page, "third.png", 100);
  await tree.getByRole("button", { name: "Invert and layer", exact: true }).click();
  await controls.getByRole("button", { name: "Play selection" }).click();
  await expect(history(page).getByRole("button", { name: "Invert" })).toBeVisible();
  await expect(history(page).getByRole("button", { name: "New Layer" })).toHaveCount(0);
  await steps.nth(1).getByRole("checkbox").check();

  // A Stop step pauses with its message, and a step's dialog toggle shows
  // the dialog with the recorded settings.
  await steps.nth(0).getByRole("button", { name: /Invert$/ }).click();
  await page.getByRole("button", { name: "Actions panel menu" }).click();
  await page.getByRole("menuitem", { name: "Insert Stop…" }).click();
  const record = page.getByRole("dialog", { name: "Record Stop" });
  await record.getByRole("textbox", { name: "Message" }).fill("Check the image");
  await record.getByRole("button", { name: "OK" }).click();
  await expect(steps).toHaveCount(3);
  await expect(steps.nth(1)).toContainText("Stop: Check the image");
  await steps.nth(0).getByRole("button", { name: /Show the dialog/ }).click();
  await openPng(page, "fourth.png", 60);
  await tree.getByRole("button", { name: "Invert and layer", exact: true }).click();
  await controls.getByRole("button", { name: "Play selection" }).click();
  await page.getByRole("dialog", { name: /Invert/ }).getByRole("button", { name: "OK" }).click();
  const paused = page.getByRole("dialog", { name: "Action Paused" });
  await expect(paused).toContainText("Check the image");
  await paused.getByRole("button", { name: "Continue" }).click();
  await expect(history(page).getByRole("button", { name: "New Layer" })).toBeVisible();
  await expect(history(page).getByRole("button", { name: "Invert" })).toBeVisible();
  // Back to two steps, without dialogs, for the batch.
  await steps.nth(1).getByRole("button", { name: /Check the image/ }).click();
  await controls.getByRole("button", { name: "Delete" }).click();
  await expect(steps).toHaveCount(2);
  await steps.nth(0).getByRole("button", { name: /Show the dialog/ }).click();

  // Batch: two files into a ZIP of JPEGs; the documents it opens are closed.
  const tabs = await page.getByRole("tab").count();
  await page.getByRole("menuitem", { name: "File" }).click();
  await page.getByRole("menuitem", { name: "Automate" }).click();
  await page.getByRole("menuitem", { name: "Batch…" }).click();
  const batch = page.getByRole("dialog", { name: "Batch" });
  await batch.getByRole("combobox", { name: "Set" }).selectOption({ label: "Set 1" });
  await batch.getByRole("combobox", { name: "Action" }).selectOption({ label: "Invert and layer" });
  // Files one by one, or a folder (whose other files are skipped).
  const chooser = page.waitForEvent("filechooser");
  await batch.getByRole("button", { name: "Choose Files…" }).click();
  await (await chooser).setFiles([{ name: "one.png", mimeType: "image/png", buffer: grayPng(64, 48, 10) }]);
  await expect(batch.getByText("1 image", { exact: true })).toBeVisible();
  const folder = test.info().outputPath("batch-source");
  await mkdir(folder, { recursive: true });
  await writeFile(join(folder, "a.png"), grayPng(64, 48, 10));
  await writeFile(join(folder, "b.png"), grayPng(64, 48, 250));
  await writeFile(join(folder, "notes.txt"), "not an image");
  const dirChooser = page.waitForEvent("filechooser");
  await batch.getByRole("button", { name: "Choose Folder…" }).click();
  await (await dirChooser).setFiles(folder);
  await expect(batch.getByText("2 images")).toBeVisible();
  await batch.getByRole("textbox", { name: "Name suffix" }).fill("-inv");
  const download = page.waitForEvent("download");
  await batch.getByRole("button", { name: "OK" }).click();
  const zipFile = await download;
  // WebKit replaces spaces in download names.
  expect(zipFile.suggestedFilename()).toMatch(/^Invert[ _]and[ _]layer\.zip$/);
  await expect(batch.getByRole("status")).toContainText("2 of 2 images processed");
  const bytes = await readFile(await zipFile.path());
  expect(zipNames(bytes)).toEqual(["a-inv.jpg", "b-inv.jpg"]);
  // Each entry is a JPEG (stored, so its bytes follow the local header).
  const nameLen = bytes.readUInt16LE(26);
  expect(bytes.subarray(30 + nameLen, 32 + nameLen)).toEqual(Buffer.from([0xff, 0xd8]));
  await batch.getByRole("button", { name: "Done" }).click();
  await expect(page.getByRole("tab")).toHaveCount(tabs);

  // Save the set, delete it, and load it back.
  await tree.getByRole("button", { name: "Set 1", exact: true }).click();
  await page.getByRole("button", { name: "Actions panel menu" }).click();
  const saved = page.waitForEvent("download");
  await page.getByRole("menuitem", { name: "Save Actions…" }).click();
  const file = await saved;
  const json = JSON.parse(await readFile(await file.path(), "utf8"));
  expect(json.format).toBe("rasterveil-actions");
  expect(json.set.actions[0].steps).toHaveLength(2);
  await controls.getByRole("button", { name: "Delete" }).click();
  await page.getByRole("dialog", { name: "Delete Set" }).getByRole("button", { name: "Delete" }).click();
  await expect(tree.getByText("Invert and layer")).toHaveCount(0);
  await page.getByRole("button", { name: "Actions panel menu" }).click();
  const loader = page.waitForEvent("filechooser");
  await page.getByRole("menuitem", { name: "Load Actions…" }).click();
  await (await loader).setFiles({ name: "set.json", mimeType: "application/json", buffer: await readFile(await file.path()) });
  await expect(tree.getByText("Invert and layer")).toBeVisible();
});
