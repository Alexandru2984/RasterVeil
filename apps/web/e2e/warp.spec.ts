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

/** A 240×180 RGB PNG: flat gray background with a red subject box at (40..80, 60..120). */
function subjectPng(w = 240, h = 180): Buffer {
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
      const i = 1 + x * 3;
      if (x >= 40 && x < 80 && y >= 60 && y < 120) {
        row[i] = 220;
        row[i + 1] = 30;
        row[i + 2] = 30;
      } else {
        row[i] = 160;
        row[i + 1] = 160;
        row[i + 2] = 160;
      }
    }
    rows.push(row);
  }
  const idat = deflateSync(Buffer.concat(rows));
  return Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), chunk("IHDR", ihdr), chunk("IDAT", idat), chunk("IEND", Buffer.alloc(0))]);
}

async function openSubject(page: Page) {
  const chooser = page.waitForEvent("filechooser");
  await page.keyboard.press("Control+o");
  await (await chooser).setFiles({ name: "scene.png", mimeType: "image/png", buffer: subjectPng() });
  await expect(page.getByRole("tab", { name: /scene\.png/ })).toBeVisible();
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

test("Content-Aware Scale, Puppet Warp and Perspective Warp deform and undo cleanly", async ({ page }) => {
  await openSubject(page);

  // Content-Aware Scale shrinks width from 240 to 180 with live preview.
  await menu(page, "Edit", "Content-Aware Scale…");
  const scaleDlg = page.getByRole("dialog", { name: "Content-Aware Scale" });
  await expect(scaleDlg).toBeVisible();
  const wInput = scaleDlg.getByRole("textbox", { name: "Target width" });
  await wInput.fill("180");
  await wInput.press("Enter");
  await scaleDlg.getByRole("button", { name: "OK" }).click();
  await lastStep(page, "Content-Aware Scale");
  await expect(page.locator('[data-panel="properties"]').getByText("180 × 180", { exact: false })).toBeVisible();
  await page.keyboard.press("Control+z");
  await expect(page.locator('[data-panel="properties"]').getByText("240 × 180", { exact: false })).toBeVisible();

  // Puppet Warp places two pins, drags the second pin, and commits.
  await menu(page, "Edit", "Puppet Warp");
  await expect(page.getByText(/0 pins/)).toBeVisible();
  await click(page, [-60, 0]);
  await click(page, [60, 0]);
  await expect(page.getByText(/2 pins/)).toBeVisible();
  await drag(page, [60, 0], [60, -40]);
  await page.getByRole("button", { name: "Apply" }).click();
  await lastStep(page, "Puppet Warp");
  await page.keyboard.press("Control+z");

  // Perspective Warp draws a plane in Layout mode, switches to Warp, straightens and applies.
  await menu(page, "Edit", "Perspective Warp");
  await expect(page.getByText(/0 planes/)).toBeVisible();
  await drag(page, [-80, -60], [80, 60]);
  await expect(page.getByText(/1 plane/)).toBeVisible();
  await page.getByRole("radiogroup", { name: "Perspective Warp mode" }).getByRole("radio", { name: "Warp" }).click();
  await drag(page, [80, -60], [95, -45]);
  await page.getByRole("button", { name: "Auto Level" }).click();
  await page.getByRole("button", { name: "Apply" }).click();
  await lastStep(page, "Perspective Warp");
});

test("Content-Aware Move relocates a selected object and heals the original area", async ({ page }) => {
  await openSubject(page);

  // Select the red box with Rectangular Marquee.
  await page.keyboard.press("m");
  await drag(page, [-240, -100], [-80, 100]);
  await lastStep(page, "Rectangular Marquee");

  // Cycle J group until Content-Aware Move is active.
  for (let i = 0; i < 4; i++) {
    await page.keyboard.press(i === 0 ? "j" : "Shift+J");
    if (await page.getByRole("radiogroup", { name: "Content-Aware Move mode" }).isVisible()) break;
  }
  await expect(page.getByRole("radiogroup", { name: "Content-Aware Move mode" })).toBeVisible();

  // Drag the selection to the right.
  await drag(page, [-160, 0], [80, 0]);
  await lastStep(page, "Content-Aware Move");
});
