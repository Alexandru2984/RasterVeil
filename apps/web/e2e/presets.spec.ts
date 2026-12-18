import { expect, test, type Page } from "@playwright/test";
import { REPORT_ONLY } from "./console";

const errors: string[] = [];

test.beforeEach(async ({ page }) => {
  errors.length = 0;
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => {
    if (m.type() === "error" && !/api\/v1|Failed to load resource/.test(m.text()) && !REPORT_ONLY.test(m.text())) errors.push(m.text());
  });
  await page.goto("/");
  await expect(page.getByRole("button", { name: "New…" })).toBeEnabled();
});

test.afterEach(() => {
  expect(errors, errors.join("\n")).toEqual([]);
});

async function newDoc(page: Page) {
  await page.getByRole("button", { name: "New…" }).click();
  const dlg = page.getByRole("dialog", { name: "New Document" });
  await expect(dlg).toBeVisible();
  await dlg.getByRole("textbox", { name: "Width" }).fill("200");
  await dlg.getByRole("textbox", { name: "Height" }).fill("200");
  await dlg.getByRole("button", { name: "Create" }).click();
  await expect(page.getByRole("tab", { name: /Untitled/ })).toBeVisible();
}

async function menu(page: Page, top: string, ...items: string[]) {
  await page.getByRole("menuitem", { name: top, exact: true }).click();
  for (const [i, item] of items.entries()) {
    const escaped = item.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const loc = page.getByRole("menuitem", { name: new RegExp(`^${escaped}(\\s|$)`) }).last();
    if (i < items.length - 1) await loc.hover();
    else await loc.click();
  }
}

/** Minimal valid ASE binary with 1 RGB swatch. */
function makeAse(name: string, r: number, g: number, b: number): Buffer {
  const chars = name.length + 1;
  const bodyLen = 2 + chars * 2 + 4 + 12 + 2;
  const buf = Buffer.alloc(12 + 6 + bodyLen);
  let p = 0;
  buf.write("ASEF", p, "ascii");
  p += 4;
  buf.writeUInt16BE(1, p);
  p += 2;
  buf.writeUInt16BE(0, p);
  p += 2;
  buf.writeUInt32BE(1, p);
  p += 4;
  buf.writeUInt16BE(0x0001, p);
  p += 2;
  buf.writeUInt32BE(bodyLen, p);
  p += 4;
  buf.writeUInt16BE(chars, p);
  p += 2;
  for (let i = 0; i < name.length; i++) {
    buf.writeUInt16BE(name.charCodeAt(i), p);
    p += 2;
  }
  buf.writeUInt16BE(0, p);
  p += 2;
  buf.write("RGB ", p, "ascii");
  p += 4;
  buf.writeFloatBE(r, p);
  p += 4;
  buf.writeFloatBE(g, p);
  p += 4;
  buf.writeFloatBE(b, p);
  p += 4;
  buf.writeUInt16BE(2, p);
  return buf;
}

/** Minimal valid Photoshop GRD v3 binary with 1 two-stop gradient. */
function makeGrdV3(name: string): Buffer {
  const nameBytes = Buffer.from(name, "ascii");
  const parts: Buffer[] = [];
  const hdr = Buffer.alloc(8);
  hdr.write("8BGR", 0, "ascii");
  hdr.writeUInt16BE(3, 4);
  hdr.writeUInt16BE(1, 6);
  parts.push(hdr);
  parts.push(Buffer.from([nameBytes.length]), nameBytes);

  const body = Buffer.alloc(2 + 2 * 18 + 2 + 2 * 10 + 6);
  let p = 0;
  body.writeUInt16BE(2, p); // 2 color stops
  p += 2;
  // stop 0: red
  body.writeUInt32BE(0, p);
  body.writeUInt32BE(50, p + 4);
  body.writeUInt16BE(0, p + 8); // RGB
  body.writeUInt16BE(65535, p + 10);
  body.writeUInt16BE(0, p + 12);
  body.writeUInt16BE(0, p + 14);
  body.writeUInt16BE(0, p + 16);
  p += 18;
  // stop 1: cyan
  body.writeUInt32BE(4096, p);
  body.writeUInt32BE(50, p + 4);
  body.writeUInt16BE(0, p + 8);
  body.writeUInt16BE(0, p + 10);
  body.writeUInt16BE(65535, p + 12);
  body.writeUInt16BE(65535, p + 14);
  body.writeUInt16BE(0, p + 16);
  p += 18;
  // 2 transparency stops
  body.writeUInt16BE(2, p);
  p += 2;
  body.writeUInt32BE(0, p);
  body.writeUInt32BE(50, p + 4);
  body.writeUInt16BE(255, p + 8);
  p += 10;
  body.writeUInt32BE(4096, p);
  body.writeUInt32BE(50, p + 4);
  body.writeUInt16BE(255, p + 8);
  parts.push(body);
  return Buffer.concat(parts);
}

/** Minimal valid Photoshop PAT (8BPT v1) uncompressed 4×4 RGB pattern. */
function makePat(name: string): Buffer {
  const w = 4;
  const h = 4;
  const chunks: Buffer[] = [];
  const pushU32 = (n: number) => {
    const b = Buffer.alloc(4);
    b.writeUInt32BE(n);
    chunks.push(b);
  };
  const pushU16 = (n: number) => {
    const b = Buffer.alloc(2);
    b.writeUInt16BE(n);
    chunks.push(b);
  };
  const pushU8 = (n: number) => chunks.push(Buffer.from([n]));
  const pushStr = (s: string) => chunks.push(Buffer.from(s, "ascii"));

  pushStr("8BPT");
  pushU16(1);
  pushU32(1); // 1 pattern

  pushU32(1); // pattern version
  pushU32(3); // RGB mode
  pushU16(h);
  pushU16(w);
  pushU32(name.length + 1);
  for (let i = 0; i < name.length; i++) pushU16(name.charCodeAt(i));
  pushU16(0);
  const id = "pat-e2e-1";
  pushU8(id.length);
  pushStr(id);

  // Virtual Memory Array List (v3)
  const vmaChunks: Buffer[] = [];
  const vU32 = (n: number) => {
    const b = Buffer.alloc(4);
    b.writeUInt32BE(n);
    vmaChunks.push(b);
  };
  vU32(3); // version
  // placeholder for vma length
  const vmaBody: Buffer[] = [];
  const bU32 = (n: number) => {
    const b = Buffer.alloc(4);
    b.writeUInt32BE(n);
    vmaBody.push(b);
  };
  bU32(0);
  bU32(0);
  bU32(h);
  bU32(w);
  bU32(3); // 3 channels (R, G, B)
  for (let ch = 0; ch < 3; ch++) {
    bU32(1); // written = true
    const pixels = Buffer.alloc(w * h);
    for (let y = 0; y < h; y++) {
      for (let x = 0; x < w; x++) {
        pixels[y * w + x] = (x + y) % 2 === 0 ? (ch === 0 ? 230 : 40) : 240;
      }
    }
    const chPayload = Buffer.concat([
      Buffer.from([0, 0, 0, 8]), // depth = 8
      Buffer.from([0, 0, 0, 0, 0, 0, 0, 0]),
      (() => {
        const b = Buffer.alloc(8);
        b.writeUInt32BE(h, 0);
        b.writeUInt32BE(w, 4);
        return b;
      })(),
      Buffer.from([0, 8, 0]), // depth16 = 8, compression = 0 (raw)
      pixels,
    ]);
    bU32(chPayload.length);
    vmaBody.push(chPayload);
  }
  const bodyBuf = Buffer.concat(vmaBody);
  vU32(bodyBuf.length);
  chunks.push(Buffer.concat(vmaChunks), bodyBuf);
  return Buffer.concat(chunks);
}

/** Minimal valid Photoshop ASL (8BSL v2) with a Drop Shadow style. */
function makeAsl(name: string): Buffer {
  const w: number[] = [];
  const u8 = (n: number) => w.push(n & 0xff);
  const u16 = (n: number) => w.push((n >> 8) & 0xff, n & 0xff);
  const u32 = (n: number) => w.push((n >>> 24) & 0xff, (n >>> 16) & 0xff, (n >>> 8) & 0xff, n & 0xff);
  const f64 = (n: number) => {
    const b = Buffer.alloc(8);
    b.writeDoubleBE(n);
    w.push(...b);
  };
  const ascii = (s: string) => {
    for (let i = 0; i < s.length; i++) u8(s.charCodeAt(i));
  };
  const utf16 = (s: string) => {
    u32(s.length + 1);
    for (let i = 0; i < s.length; i++) u16(s.charCodeAt(i));
    u16(0);
  };
  const key = (k: string) => {
    u32(0);
    ascii(k);
  };

  // Build style descriptor body
  const descStart = w.length;
  u32(16); // descriptor version
  utf16(""); // class name
  key("Styl");
  u32(2); // 2 items: Nm  and Lefx

  key("Nm  ");
  ascii("TEXT");
  utf16(name);

  key("Lefx");
  ascii("Objc");
  utf16("");
  key("Lefx");
  u32(1); // 1 effect: DrSh

  key("DrSh");
  ascii("Objc");
  utf16("");
  key("DrSh");
  u32(4); // enab, Opct, Dstn, blur
  key("enab");
  ascii("bool");
  u8(1);
  key("Opct");
  ascii("UntF");
  ascii("#Prc");
  f64(70);
  key("Dstn");
  ascii("UntF");
  ascii("#Pxl");
  f64(8);
  key("blur");
  ascii("UntF");
  ascii("#Pxl");
  f64(10);

  const desc = Buffer.from(w.slice(descStart));
  const padded = (desc.length + 3) & ~3;
  const out = Buffer.alloc(12 + 4 + padded);
  out.writeUInt16BE(2, 0);
  out.write("8BSL", 2, "ascii");
  out.writeUInt16BE(3, 6);
  out.writeUInt32BE(1, 8);
  out.writeUInt32BE(desc.length, 12);
  desc.copy(out, 16);
  return out;
}

test("Preset panels (Swatches, Gradients, Patterns, Styles) and ASE/GRD/PAT/ASL import work end-to-end", async ({ page }) => {
  await newDoc(page);

  // Switch to the Design workspace so Swatches, Gradients, Patterns and Styles are all open.
  await menu(page, "Window", "Workspace", "Design");
  const swatchesPanel = page.locator('[data-panel="swatches"]');
  const gradientsPanel = page.locator('[data-panel="gradients"]');
  const patternsPanel = page.locator('[data-panel="patterns"]');
  const stylesPanel = page.locator('[data-panel="styles"]');
  await expect(swatchesPanel).toBeVisible();
  await expect(gradientsPanel).toBeVisible();
  await expect(patternsPanel).toBeVisible();
  await expect(stylesPanel).toBeVisible();

  // Swatches: import .ase and verify swatch appears and is clickable.
  const aseChooser = page.waitForEvent("filechooser");
  await swatchesPanel.getByRole("button", { name: "Import Swatches… (.ase)" }).click();
  await (await aseChooser).setFiles({ name: "palette.ase", mimeType: "application/octet-stream", buffer: makeAse("Test Coral", 1, 0.4, 0.3) });
  await expect(swatchesPanel.getByRole("button", { name: "Swatch Test Coral" })).toBeVisible();
  await swatchesPanel.getByRole("button", { name: "Swatch Test Coral" }).click();

  // Gradients: import .grd v3, select it, and verify Gradient tool picks it up.
  const grdChooser = page.waitForEvent("filechooser");
  await gradientsPanel.getByRole("button", { name: "Import Gradients… (.grd)" }).click();
  await (await grdChooser).setFiles({ name: "sunset.grd", mimeType: "application/octet-stream", buffer: makeGrdV3("Sunset V3") });
  const gradBtn = gradientsPanel.getByRole("button", { name: "Gradient Sunset V3" });
  await expect(gradBtn).toBeVisible();
  await gradBtn.click();
  await page.keyboard.press("g");
  const gradSelect = page.getByRole("combobox", { name: "Gradient" });
  await expect(gradSelect).toHaveValue("custom");
  await expect(gradSelect.locator("option:checked")).toHaveText("Sunset V3");

  // Patterns: import .pat (8BPT), select it and fill the active layer.
  const patChooser = page.waitForEvent("filechooser");
  await patternsPanel.getByRole("button", { name: "Import Patterns… (.pat)" }).click();
  await (await patChooser).setFiles({ name: "checker.pat", mimeType: "application/octet-stream", buffer: makePat("Checker Pat") });
  const patBtn = patternsPanel.getByRole("button", { name: "Pattern Checker Pat" });
  await expect(patBtn).toBeVisible();
  await patBtn.click();
  await patternsPanel.getByRole("button", { name: "Fill Layer" }).click();

  // Styles: import .asl (8BSL) and apply it to the active layer.
  const aslChooser = page.waitForEvent("filechooser");
  await stylesPanel.getByRole("button", { name: "Import Styles… (.asl)" }).click();
  await (await aslChooser).setFiles({ name: "shadow.asl", mimeType: "application/octet-stream", buffer: makeAsl("ASL Shadow") });
  const styleBtn = stylesPanel.getByRole("button", { name: "Style ASL Shadow" });
  await expect(styleBtn).toBeVisible();
  await styleBtn.click();

  // Verify the active layer shows the fx indicator after applying the style.
  await expect(page.getByRole("button", { name: "Layer style" }).first()).toBeVisible();
});

test("Custom keyboard shortcuts and custom workspaces persist and apply cleanly", async ({ page }) => {
  await newDoc(page);

  // Open Edit ▸ Keyboard Shortcuts… and assign Ctrl+Alt+7 to Swatches.
  await menu(page, "Edit", "Keyboard Shortcuts…");
  const dlg = page.getByRole("dialog", { name: "Keyboard Shortcuts" });
  await expect(dlg).toBeVisible();
  await dlg.getByRole("textbox", { name: "Search shortcuts" }).fill("Swatches");
  const swatchBtn = dlg.getByRole("button", { name: "Shortcut for Swatches", exact: true });
  await swatchBtn.click();
  await expect(swatchBtn).toHaveText("Press keys…");
  await page.keyboard.press("Control+Alt+7");
  await expect(swatchBtn).toHaveText("Ctrl+Alt+7");

  // Trigger a conflict against Gradients and cancel it.
  await dlg.getByRole("textbox", { name: "Search shortcuts" }).fill("Gradients");
  await dlg.getByRole("button", { name: "Shortcut for Gradients", exact: true }).click();
  await page.keyboard.press("Control+Alt+7");
  await expect(dlg.getByRole("alert")).toContainText("already assigned to Swatches");
  await dlg.getByRole("button", { name: "Cancel" }).click();
  await dlg.getByRole("button", { name: "Done" }).click();

  // Verify Ctrl+Alt+7 toggles the Swatches panel.
  await expect(page.locator('[data-panel="swatches"]')).toBeHidden();
  await page.keyboard.press("Control+Alt+7");
  await expect(page.locator('[data-panel="swatches"]')).toBeVisible();

  // Reset shortcuts back to defaults.
  await menu(page, "Edit", "Keyboard Shortcuts…");
  const dlg2 = page.getByRole("dialog", { name: "Keyboard Shortcuts" });
  await dlg2.getByRole("button", { name: "Reset All Defaults" }).click();
  await dlg2.getByRole("button", { name: "Done" }).click();

  // Workspaces: switch to Painting, enable Info, save as "My Studio", switch to Essentials, then restore "My Studio".
  await menu(page, "Window", "Workspace", "Painting");
  await expect(page.locator('[data-panel="brushes"]')).toBeVisible();
  await expect(page.locator('[data-panel="info"]')).toBeHidden();
  await menu(page, "Window", "Info");
  await expect(page.locator('[data-panel="info"]')).toBeVisible();

  await menu(page, "Window", "Workspace", "New Workspace…");
  const wsDlg = page.getByRole("dialog", { name: "New Workspace" });
  await wsDlg.getByRole("textbox", { name: "Workspace name" }).fill("My Studio");
  await wsDlg.getByRole("button", { name: "Save" }).click();

  await menu(page, "Window", "Workspace", "Essentials");
  await expect(page.locator('[data-panel="brushes"]')).toBeHidden();

  await menu(page, "Window", "Workspace", "My Studio");
  await expect(page.locator('[data-panel="brushes"]')).toBeVisible();
  await expect(page.locator('[data-panel="info"]')).toBeVisible();

  // Delete the custom workspace and return to Essentials.
  await menu(page, "Window", "Workspace", "Delete Workspace", "Delete My Studio");
  await expect(page.locator('[data-panel="brushes"]')).toBeHidden();
});
