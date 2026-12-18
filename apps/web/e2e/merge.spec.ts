import { expect, test, type Page } from "@playwright/test";
import { crc32, deflateSync } from "node:zlib";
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

function encodeRgbPng(w: number, h: number, pixel: (x: number, y: number) => [number, number, number]): Buffer {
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
      const [r, g, b] = pixel(x, y);
      row[1 + x * 3] = r;
      row[2 + x * 3] = g;
      row[3 + x * 3] = b;
    }
    rows.push(row);
  }
  const idat = deflateSync(Buffer.concat(rows));
  return Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), chunk("IHDR", ihdr), chunk("IDAT", idat), chunk("IEND", Buffer.alloc(0))]);
}

/** Deterministic textured 220×120 panorama scene split into overlapping left/right 140×120 PNGs. */
function panoramaPair(): [Buffer, Buffer] {
  const w = 220;
  const h = 120;
  const scene = new Uint8Array(w * h * 3);
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      const i = (y * w + x) * 3;
      scene[i] = Math.round(50 + (120 * x) / w);
      scene[i + 1] = Math.round(60 + (110 * y) / h);
      scene[i + 2] = Math.round(140 - (70 * x) / w);
    }
  }
  for (let k = 0; k < 45; k++) {
    const rx = ((k * 37) % 192) + 8;
    const ry = ((k * 53) % 92) + 8;
    const col = k % 3 === 0 ? [235, 45, 45] : k % 3 === 1 ? [35, 210, 65] : [40, 80, 235];
    for (let y = ry; y < ry + 12; y++) {
      for (let x = rx; x < rx + 12; x++) {
        const i = (y * w + x) * 3;
        scene[i] = col[0]!;
        scene[i + 1] = col[1]!;
        scene[i + 2] = col[2]!;
      }
    }
  }
  const left = encodeRgbPng(140, h, (x, y) => {
    const i = (y * w + x) * 3;
    return [scene[i]!, scene[i + 1]!, scene[i + 2]!];
  });
  const right = encodeRgbPng(140, h, (x, y) => {
    const i = (y * w + (x + 80)) * 3;
    return [Math.round(scene[i]! * 0.8), Math.round(scene[i + 1]! * 0.8), Math.round(scene[i + 2]! * 0.8)];
  });
  return [left, right];
}

function focusPair(): [Buffer, Buffer] {
  const w = 120;
  const h = 80;
  const near = encodeRgbPng(w, h, (x, y) => {
    const c = (Math.floor(x / 3) + Math.floor(y / 3)) % 2 === 0 ? 230 : 25;
    const v = x < 60 ? c : 128;
    return [v, v, v];
  });
  const far = encodeRgbPng(w, h, (x, y) => {
    const c = (Math.floor(x / 3) + Math.floor(y / 3)) % 2 === 0 ? 230 : 25;
    const v = x >= 60 ? c : 128;
    return [v, v, v];
  });
  return [near, far];
}

function hdrBrackets(): [Buffer, Buffer, Buffer] {
  const w = 96;
  const h = 64;
  const toByte = (v: number) => Math.max(0, Math.min(255, Math.round(v * 255)));
  const make = (mult: number) =>
    encodeRgbPng(w, h, (x, y) => {
      const base = x < 32 ? 0.08 + 0.04 * (((x + y) % 6) / 5) : x < 64 ? 0.35 : 0.95 + 0.5 * (((x + y) % 6) / 5);
      const v = toByte(base * mult);
      return [v, v, v];
    });
  return [make(0.35), make(1.0), make(2.5)];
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

const history = (page: Page) => page.getByRole("list", { name: "History states" });
const lastStep = (page: Page, name: string) => expect(history(page).locator('button[aria-current="step"]')).toHaveText(name);

test("Photomerge, Auto-Align Layers and Auto-Blend Layers stitch overlapping frames", async ({ page }) => {
  const [left, right] = panoramaPair();

  await menu(page, "File", "Automate", "Photomerge…");
  const dlg = page.getByRole("dialog", { name: "Photomerge" });
  await expect(dlg).toBeVisible();
  const chooser = page.waitForEvent("filechooser");
  await dlg.getByRole("button", { name: "Add Files…" }).click();
  await (await chooser).setFiles([
    { name: "left.png", mimeType: "image/png", buffer: left },
    { name: "right.png", mimeType: "image/png", buffer: right },
  ]);
  await dlg.getByRole("button", { name: "Stitch" }).click();

  await expect(page.getByRole("tab", { name: /Panorama/ })).toBeVisible();
  await lastStep(page, "Photomerge");
  // Expanded canvas width should be ~220 px (was 140 px).
  await expect(page.getByRole("contentinfo", { name: "Status" })).toContainText(/2[12]\d × 12\d px/);

  // Undo reverts Photomerge back to 140 × 120.
  await page.keyboard.press("Control+z");
  await expect(page.getByRole("contentinfo", { name: "Status" })).toContainText("140 × 120 px");

  // Run Auto-Align Layers and Auto-Blend Layers individually from Edit menu.
  await menu(page, "Edit", "Auto-Align Layers…");
  const alignDlg = page.getByRole("dialog", { name: "Auto-Align Layers" });
  await alignDlg.getByRole("combobox", { name: "Projection" }).selectOption("reposition");
  await alignDlg.getByRole("button", { name: "OK" }).click();
  await lastStep(page, "Auto-Align Layers");
  await expect(page.getByRole("contentinfo", { name: "Status" })).toContainText(/2[12]\d × 12\d px/);

  await menu(page, "Edit", "Auto-Blend Layers…");
  const blendDlg = page.getByRole("dialog", { name: "Auto-Blend Layers" });
  await blendDlg.getByRole("button", { name: "OK" }).click();
  await lastStep(page, "Auto-Blend Layers (Panorama)");
});

test("Focus Stack and Merge to HDR (32-bit Linear and Exposure Fusion) work end-to-end", async ({ page }) => {
  // 1. Focus Stack from two files
  const [near, far] = focusPair();
  await menu(page, "File", "Automate", "Focus Stack…");
  const fsDlg = page.getByRole("dialog", { name: "Focus Stack" });
  await expect(fsDlg).toBeVisible();
  const fsChooser = page.waitForEvent("filechooser");
  await fsDlg.getByRole("button", { name: "Add Files…" }).click();
  await (await fsChooser).setFiles([
    { name: "near.png", mimeType: "image/png", buffer: near },
    { name: "far.png", mimeType: "image/png", buffer: far },
  ]);
  await fsDlg.getByRole("checkbox", { name: "Auto-Align Source Images" }).uncheck();
  await fsDlg.getByRole("button", { name: "Merge Focus" }).click();
  await expect(page.getByRole("tab", { name: /Focus Stack/ })).toBeVisible();
  await lastStep(page, "Auto-Blend Layers (Focus Stack)");

  // 2. Merge to HDR (32-bit Linear HDR) from three bracketed exposures
  const [dark, mid, bright] = hdrBrackets();
  await menu(page, "File", "Automate", "Merge to HDR…");
  const hdrDlg = page.getByRole("dialog", { name: "Merge to HDR" });
  await expect(hdrDlg).toBeVisible();
  await hdrDlg.getByRole("radiogroup", { name: "Source" }).getByRole("radio", { name: /Image Files/ }).click();
  const hdrChooser = page.waitForEvent("filechooser");
  await hdrDlg.getByRole("button", { name: "Add Files…" }).click();
  await (await hdrChooser).setFiles([
    { name: "ev-minus2.png", mimeType: "image/png", buffer: dark },
    { name: "ev-0.png", mimeType: "image/png", buffer: mid },
    { name: "ev-plus2.png", mimeType: "image/png", buffer: bright },
  ]);
  await hdrDlg.getByRole("checkbox", { name: "Attempt to Automatically Align Source Images" }).uncheck();
  await hdrDlg.getByRole("button", { name: "Merge" }).click();

  await expect(page.getByRole("tab", { name: /HDR Merge/ })).toBeVisible();
  await lastStep(page, "Merge to HDR (32-bit)");
  await expect(page.getByRole("contentinfo", { name: "Status" })).toContainText("32-bit");

  // Undo restores 8-bit, then run Exposure Fusion on the open bracket layers.
  await page.keyboard.press("Control+z");
  await expect(page.getByRole("contentinfo", { name: "Status" })).toContainText("8-bit");

  await menu(page, "File", "Automate", "Merge to HDR…");
  const efDlg = page.getByRole("dialog", { name: "Merge to HDR" });
  await efDlg.getByRole("radiogroup", { name: "HDR mode" }).getByRole("radio", { name: "Exposure Fusion" }).click();
  await efDlg.getByRole("checkbox", { name: "Attempt to Automatically Align Source Images" }).uncheck();
  await efDlg.getByRole("button", { name: "Merge" }).click();
  await lastStep(page, "Merge to HDR (Exposure Fusion)");
});
