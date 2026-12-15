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

async function newDocument(page: Page, w = 800, h = 600) {
  await page.getByRole("button", { name: "New…" }).click();
  const dlg = page.getByRole("dialog", { name: "New Document" });
  await dlg.getByLabel("Width", { exact: true }).fill(String(w));
  await dlg.getByLabel("Width", { exact: true }).press("Tab");
  await dlg.getByLabel("Height", { exact: true }).fill(String(h));
  await dlg.getByLabel("Height", { exact: true }).press("Tab");
  await dlg.getByRole("button", { name: "Create" }).click();
  await expect(page.getByRole("tab", { name: /Untitled/ })).toBeVisible();
}

function history(page: Page) {
  return page.getByRole("list", { name: "History states" });
}

async function stroke(page: Page, from: [number, number], to: [number, number]) {
  const box = await page.getByTestId("viewport").boundingBox();
  if (!box) throw new Error("no viewport");
  const cx = box.x + box.width / 2;
  const cy = box.y + box.height / 2;
  await page.mouse.move(cx + from[0], cy + from[1]);
  await page.mouse.down();
  for (let i = 1; i <= 10; i++) await page.mouse.move(cx + from[0] + ((to[0] - from[0]) * i) / 10, cy + from[1] + ((to[1] - from[1]) * i) / 10);
  await page.mouse.up();
}

test("creates a document and paints with undo/redo", async ({ page }) => {
  await newDocument(page);
  await expect(page.getByRole("tree", { name: "Layers" }).getByText("Background")).toBeVisible();
  await page.keyboard.press("b");
  await stroke(page, [-100, -50], [120, 60]);
  await expect(history(page).getByRole("button", { name: "Brush Tool", exact: true })).toBeVisible();
  await page.keyboard.press("Control+z");
  await expect(history(page).getByRole("button", { name: "Opened" })).toHaveAttribute("aria-current", "step");
  await page.keyboard.press("Control+Shift+z");
  await expect(history(page).getByRole("button", { name: "Brush Tool", exact: true })).toHaveAttribute("aria-current", "step");
});

test("applies a filter through the live preview dialog", async ({ page }) => {
  await newDocument(page, 400, 300);
  await page.keyboard.press("b");
  await stroke(page, [-60, 0], [60, 0]);
  await page.getByRole("menuitem", { name: "Filter" }).click();
  await page.getByRole("menuitem", { name: "Blur", exact: true }).click();
  await page.getByRole("menuitem", { name: "Gaussian Blur…" }).click();
  const dlg = page.getByRole("dialog", { name: "Gaussian Blur" });
  await expect(dlg.getByRole("button", { name: "OK" })).toBeEnabled();
  await dlg.getByRole("button", { name: "OK" }).click();
  await expect(history(page).getByRole("button", { name: "Gaussian Blur" })).toBeVisible();
});

test("adds layers and exports a PNG", async ({ page }) => {
  await newDocument(page, 320, 240);
  await page.keyboard.press("Control+Shift+n");
  await expect(page.getByRole("tree", { name: "Layers" }).getByText("Layer 1")).toBeVisible();
  await page.getByRole("menuitem", { name: "File" }).click();
  await page.getByRole("menuitem", { name: "Export As…" }).click();
  const dlg = page.getByRole("dialog", { name: "Export As" });
  const download = page.waitForEvent("download");
  await dlg.getByRole("button", { name: "Export" }).click();
  const file = await download;
  expect(file.suggestedFilename()).toMatch(/\.png$/);
  const path = await file.path();
  const { readFileSync } = await import("node:fs");
  const bytes = readFileSync(path);
  expect([...bytes.subarray(0, 8)]).toEqual([137, 80, 78, 71, 13, 10, 26, 10]);
  expect(bytes.readUInt32BE(16)).toBe(320);
  expect(bytes.readUInt32BE(20)).toBe(240);
});

test("saves to the local library and reopens", async ({ page }) => {
  await newDocument(page, 200, 100);
  await page.keyboard.press("Control+s");
  await expect(page.getByText(/Saved “Untitled”/)).toBeVisible();
  await page.getByRole("tab", { name: /Untitled/ }).getByRole("button", { name: /Close/ }).click();
  await expect(page.getByRole("button", { name: "New…" })).toBeVisible();
  await page.getByRole("button", { name: "Projects" }).click();
  const dlg = page.getByRole("dialog", { name: "Projects" });
  await expect(dlg.getByText("200 × 100", { exact: false })).toBeVisible();
  await dlg.getByRole("button", { name: "Open" }).first().click();
  await expect(page.getByRole("tab", { name: /Untitled/ })).toBeVisible();
});

for (const fmt of [
  { ext: "psd", label: "Photoshop (layered PSD)", magic: [0x38, 0x42, 0x50, 0x53] },
  { ext: "ora", label: "OpenRaster (layered ORA)", magic: [0x50, 0x4b, 0x03, 0x04] },
]) {
  test(`exports and reopens layers as ${fmt.ext.toUpperCase()}`, async ({ page }) => {
    await newDocument(page, 320, 240);
    await page.keyboard.press("b");
    await stroke(page, [-80, -40], [80, 40]);
    await page.keyboard.press("Control+Shift+n");
    await stroke(page, [-80, 40], [80, -40]);
    await page.getByRole("menuitem", { name: "File" }).click();
    await page.getByRole("menuitem", { name: "Export As…" }).click();
    const dlg = page.getByRole("dialog", { name: "Export As" });
    await dlg.getByLabel("Format").selectOption(fmt.ext);
    await expect(dlg.getByText(/Keeps layers, groups, masks/)).toBeVisible();
    const download = page.waitForEvent("download");
    await dlg.getByRole("button", { name: "Export" }).click();
    const file = await download;
    expect(file.suggestedFilename()).toMatch(new RegExp(`\\.${fmt.ext}$`));
    const { readFileSync } = await import("node:fs");
    const bytes = readFileSync(await file.path());
    expect([...bytes.subarray(0, 4)]).toEqual(fmt.magic);

    const chooser = page.waitForEvent("filechooser");
    await page.keyboard.press("Control+o");
    await (await chooser).setFiles({ name: `layers.${fmt.ext}`, mimeType: "application/octet-stream", buffer: bytes });
    await expect(page.getByRole("tab", { name: new RegExp(`layers\\.${fmt.ext}`) })).toBeVisible();
    const layers = page.getByRole("tree", { name: "Layers" });
    await expect(layers.getByText("Layer 1")).toBeVisible();
    await expect(layers.getByText("Background")).toBeVisible();
  });
}

test("converts the document to another color space with undo", async ({ page }) => {
  await newDocument(page, 200, 150);
  await page.getByRole("menuitem", { name: "Image" }).click();
  await page.getByRole("menuitem", { name: "Color Space…" }).click();
  const dlg = page.getByRole("dialog", { name: "Color Space" });
  await dlg.getByLabel("Working space").selectOption("display-p3");
  await dlg.getByRole("button", { name: "OK" }).click();
  await expect(history(page).getByRole("button", { name: "Convert Color Space" })).toHaveAttribute("aria-current", "step");
  await page.keyboard.press("Control+z");
  await expect(history(page).getByRole("button", { name: "Opened" })).toHaveAttribute("aria-current", "step");
});
