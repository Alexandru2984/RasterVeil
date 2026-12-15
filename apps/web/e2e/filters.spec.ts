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

/** An 8-bit RGB PNG with gradients and hard edges. */
function patternPng(w: number, h: number): Buffer {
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
      const block = (Math.floor(x / 40) + Math.floor(y / 40)) % 2;
      row[1 + x * 3] = Math.round((x / w) * 255);
      row[2 + x * 3] = block ? 220 : 40;
      row[3 + x * 3] = Math.round((y / h) * 255);
    }
    rows.push(row);
  }
  return Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), chunk("IHDR", ihdr), chunk("IDAT", deflateSync(Buffer.concat(rows))), chunk("IEND", Buffer.alloc(0))]);
}

const history = (page: Page) => page.getByRole("list", { name: "History states" });

async function openFilter(page: Page, group: string, label: string) {
  await page.getByRole("menuitem", { name: "Filter", exact: true }).click();
  await page.getByRole("menuitem", { name: group, exact: true }).click();
  await page.getByRole("menuitem", { name: `${label}…`, exact: true }).click();
  const dlg = page.getByRole("dialog", { name: label, exact: true });
  await expect(dlg.getByRole("button", { name: "OK" })).toBeEnabled();
  return dlg;
}

/** Clicks the canvas `dx`, `dy` CSS pixels from its center. */
async function clickCanvas(page: Page, dx: number, dy: number) {
  const box = await page.getByTestId("render-canvas").boundingBox();
  if (!box) throw new Error("no render canvas");
  await page.mouse.click(box.x + box.width / 2 + dx, box.y + box.height / 2 + dy);
}

// Every filter added with the Photoshop-parity filter set: Filter menu group,
// menu label and the history state it adds.
const NEW_FILTERS: [string, string, string][] = [
  ["Blur", "Lens Blur", "Lens Blur"],
  ["Blur Gallery", "Field Blur", "Field Blur"],
  ["Blur Gallery", "Iris Blur", "Iris Blur"],
  ["Blur Gallery", "Tilt-Shift", "Tilt-Shift"],
  ["Distort", "Ripple", "Ripple"],
  ["Distort", "Shear", "Shear"],
  ["Distort", "Spherize", "Spherize"],
  ["Distort", "ZigZag", "ZigZag"],
  ["Noise", "Reduce Noise", "Reduce Noise"],
  ["Noise", "Dust & Scratches", "Dust & Scratches"],
  ["Render", "Clouds", "Clouds"],
  ["Render", "Difference Clouds", "Difference Clouds"],
  ["Render", "Lens Flare", "Lens Flare"],
  ["Render", "Lighting Effects", "Lighting Effects"],
  ["Sharpen", "Smart Sharpen", "Smart Sharpen"],
  ["Stylize", "Wind", "Wind"],
  ["Stylize", "Tiles", "Tiles"],
  ["Stylize", "Extrude", "Extrude"],
  ["Stylize", "Diffuse", "Diffuse"],
  ["Stylize", "Glowing Edges", "Glowing Edges"],
  ["Other", "Custom", "Custom"],
  ["Other", "Offset", "Offset"],
];

test("applies every new filter from the Filter menu", async ({ page }) => {
  test.setTimeout(180_000);
  const chooser = page.waitForEvent("filechooser");
  await page.keyboard.press("Control+o");
  await (await chooser).setFiles({ name: "pattern.png", mimeType: "image/png", buffer: patternPng(320, 240) });
  await expect(page.getByRole("tab", { name: /pattern\.png/ })).toBeVisible();

  for (const [group, label, state] of NEW_FILTERS) {
    const dlg = await openFilter(page, group, label);
    if (label === "Lens Blur") await dlg.getByRole("combobox", { name: "Source" }).selectOption("transparency");
    if (label === "Custom") {
      const cell = dlg.getByRole("spinbutton", { name: "Kernel row 3, column 3" });
      await cell.fill("7");
      await expect(cell).toHaveValue("7");
    }
    await dlg.getByRole("button", { name: "OK" }).click();
    await expect(dlg).toBeHidden();
    await expect(history(page).getByRole("button", { name: state, exact: true })).toBeVisible();
    // Back to the original pixels for the next filter.
    await page.keyboard.press("Control+z");
  }
});

test("places Field Blur pins and filter centers on the canvas", async ({ page }) => {
  const chooser = page.waitForEvent("filechooser");
  await page.keyboard.press("Control+o");
  await (await chooser).setFiles({ name: "pattern.png", mimeType: "image/png", buffer: patternPng(320, 240) });
  await expect(page.getByRole("tab", { name: /pattern\.png/ })).toBeVisible();

  const field = await openFilter(page, "Blur Gallery", "Field Blur");
  await expect(field.getByText("Pin 1 blur")).toBeVisible();
  await expect(field.getByRole("button", { name: "Remove pin 1" })).toBeDisabled();
  await clickCanvas(page, 60, 40);
  await expect(field.getByText("Pin 2 blur")).toBeVisible();
  await field.getByRole("button", { name: "Remove pin 2" }).click();
  await expect(field.getByText("Pin 2 blur")).toBeHidden();
  await clickCanvas(page, -50, 30);
  await field.getByRole("button", { name: "OK" }).click();
  await expect(history(page).getByRole("button", { name: "Field Blur", exact: true })).toBeVisible();
  // With the dialog closed, a click goes to the current tool again (no pin).
  await page.keyboard.press("Control+z");

  const flare = await openFilter(page, "Render", "Lens Flare");
  const x = flare.getByRole("textbox", { name: "Center X" });
  const before = await x.inputValue();
  await clickCanvas(page, -80, -50);
  await expect(x).not.toHaveValue(before);
  await flare.getByRole("button", { name: "Cancel" }).click();
  await expect(flare).toBeHidden();
});
