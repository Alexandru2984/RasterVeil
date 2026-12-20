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

/** An 8-bit white RGB PNG. */
function whitePng(w: number, h: number): Buffer {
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
  const row = Buffer.alloc(1 + w * 3, 255);
  row[0] = 0;
  const idat = deflateSync(Buffer.concat(Array.from({ length: h }, () => row)));
  return Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), chunk("IHDR", ihdr), chunk("IDAT", idat), chunk("IEND", Buffer.alloc(0))]);
}

async function openBlank(page: Page, w = 400, h = 300) {
  const chooser = page.waitForEvent("filechooser");
  await page.keyboard.press("Control+o");
  await (await chooser).setFiles({ name: "canvas.png", mimeType: "image/png", buffer: whitePng(w, h) });
  await expect(page.getByRole("tab", { name: /canvas\.png/ })).toBeVisible();
}

async function menu(page: Page, top: string, ...items: string[]) {
  await page.getByRole("menuitem", { name: top, exact: true }).click();
  for (const [i, item] of items.entries()) {
    await page.getByRole("menuitem", { name: item, exact: i < items.length - 1 }).click();
  }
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

async function click(page: Page, at: [number, number]) {
  const box = await page.getByTestId("viewport").boundingBox();
  if (!box) throw new Error("no viewport");
  await page.mouse.click(box.x + box.width / 2 + at[0], box.y + box.height / 2 + at[1]);
}

const history = (page: Page) => page.getByRole("list", { name: "History states" });
const lastStep = (page: Page, name: string) => expect(history(page).locator('button[aria-current="step"]')).toHaveText(name);

test("paragraph text, character/paragraph panels, runs, overset, warp and outlines", async ({ page }) => {
  await openBlank(page);

  await menu(page, "Window", "Character");
  await menu(page, "Window", "Paragraph");
  const charPanel = page.locator('[data-panel="character"]');
  const paraPanel = page.locator('[data-panel="paragraph"]');
  const propsPanel = page.locator('[data-panel="properties"]');
  await expect(charPanel).toBeVisible();
  await expect(paraPanel).toBeVisible();

  // Select Type tool and drag a paragraph box small enough that long text triggers overset.
  await page.keyboard.press("t");
  await drag(page, [-160, -80], [120, 40]);
  const editor = page.getByRole("textbox", { name: "Text" });
  await expect(editor).toBeVisible();
  await editor.fill("The quick brown fox jumps over the lazy dog again");

  // Select "quick" inside the editor using the keyboard and apply per-range Character formatting.
  await editor.press("Home");
  for (let i = 0; i < 4; i++) await editor.press("ArrowRight");
  for (let i = 0; i < 5; i++) await editor.press("Shift+ArrowRight");
  await expect(charPanel.getByText("Styling selected range (5 chars)")).toBeVisible();
  await charPanel.getByRole("button", { name: "All Caps", exact: true }).click();
  await charPanel.getByRole("button", { name: "Bold", exact: true }).click();
  await charPanel.getByRole("button", { name: /Standard Ligatures/ }).click();

  await page.getByRole("button", { name: "Commit text" }).click();
  await lastStep(page, "Type Tool");
  await expect(propsPanel.getByText(/1 styled run/)).toBeVisible();
  await expect(paraPanel.getByText(/Overset text/)).toBeVisible();

  // Switch alignment to Justify Last Left and clear fixed box height to remove overset.
  await paraPanel.getByRole("radio", { name: "Justify Last Left" }).click();
  await expect(paraPanel.getByRole("radio", { name: "Justify Last Left" })).toBeChecked();
  await paraPanel.getByRole("button", { name: "Auto height" }).click();
  await expect(paraPanel.getByText(/Overset text/)).toBeHidden();

  // Convert to Point Text, then apply Warp Text with live preview.
  await paraPanel.getByRole("button", { name: "Convert to Point Text" }).click();
  await lastStep(page, "Convert to Point Text");
  await expect(propsPanel.getByText(/point text/)).toBeVisible();

  await menu(page, "Type", "Warp Text…");
  const warpDlg = page.getByRole("dialog", { name: "Warp Text" });
  await expect(warpDlg).toBeVisible();
  await warpDlg.getByRole("combobox", { name: "Warp style" }).selectOption("arc");
  await warpDlg.getByRole("button", { name: "OK" }).click();
  await lastStep(page, "Warp Text");
  await expect(propsPanel.getByRole("button", { name: /Warp: Arc/ })).toBeVisible();

  // Export as PSD and reopen: the text layer stays editable with its warp and styled run.
  await menu(page, "File", "Export As…");
  const expDlg = page.getByRole("dialog", { name: "Export As" });
  await expDlg.getByRole("combobox", { name: "Format" }).selectOption("psd");
  const download = page.waitForEvent("download");
  await expDlg.getByRole("button", { name: "Export" }).click();
  const file = await download;
  const { readFileSync } = await import("node:fs");
  const psdBytes = readFileSync(await file.path());
  const chooser = page.waitForEvent("filechooser");
  await page.keyboard.press("Control+o");
  await (await chooser).setFiles({ name: "editable-text.psd", mimeType: "image/vnd.adobe.photoshop", buffer: psdBytes });
  await expect(page.getByRole("tab", { name: /editable-text\.psd/ })).toBeVisible();
  await expect(propsPanel.getByRole("button", { name: /Warp: Arc/ })).toBeVisible();
  await expect(propsPanel.getByText(/1 styled run/)).toBeVisible();
  // Close the reopened PSD tab and continue testing outline conversion on the original tab.
  await page.keyboard.press("Alt+w");
  await expect(page.getByRole("tab", { name: /editable-text\.psd/ })).toBeHidden();

  // Create Work Path from outlines, then Convert to Shape and Undo.
  await menu(page, "Type", "Create Work Path");
  await lastStep(page, "Create Work Path");
  await menu(page, "Window", "Paths");
  await expect(page.getByRole("list", { name: "Paths" }).getByText("Work Path")).toBeVisible();

  await menu(page, "Type", "Convert to Shape");
  await lastStep(page, "Convert to Shape");
  await expect(propsPanel.getByRole("checkbox", { name: "Fill" })).toBeVisible();

  await page.keyboard.press("Control+z");
  await lastStep(page, "Create Work Path");
  await expect(propsPanel.getByText(/point text/)).toBeVisible();
});

test("type on a path attaches to an active path, flips and releases", async ({ page }) => {
  await openBlank(page);
  await menu(page, "Window", "Paths");

  // Draw an open horizontal path in the Paths panel.
  await page.keyboard.press("p");
  await page.getByRole("radiogroup", { name: "Pen mode" }).getByRole("radio", { name: "Path" }).click();
  await click(page, [-120, 0]);
  await click(page, [120, 0]);
  await page.keyboard.press("Enter");
  await lastStep(page, "Work Path");

  // Click directly on the active path with the Type tool to create Type on a Path.
  await page.keyboard.press("t");
  await click(page, [-60, 0]);
  const editor = page.getByRole("textbox", { name: "Text" });
  await expect(editor).toBeVisible();
  await expect(page.getByText(/Text on a path/)).toBeVisible();
  await editor.fill("Path Headline");
  await page.getByRole("checkbox", { name: "Flip" }).check();
  await page.getByRole("button", { name: "Commit text" }).click();
  await lastStep(page, "Type Tool");

  const propsPanel = page.locator('[data-panel="properties"]');
  await expect(propsPanel.getByText(/type on a path/)).toBeVisible();
  await expect(propsPanel.getByRole("checkbox", { name: "Flip" })).toBeChecked();

  // Release text from the path via Type menu.
  await menu(page, "Type", "Release Text from Path");
  await lastStep(page, "Release Text from Path");
  await expect(propsPanel.getByText(/point text/)).toBeVisible();
});
