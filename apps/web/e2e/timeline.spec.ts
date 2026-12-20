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

async function menu(page: Page, top: string, item: string) {
  await page.getByRole("menuitem", { name: top, exact: true }).click();
  await page.getByRole("menuitem", { name: item }).click();
}

test("frame animation timeline creates, tweens, plays and exports animated GIF", async ({ page }) => {
  await page.getByRole("button", { name: "New…" }).click();
  const dlg = page.getByRole("dialog", { name: "New Document" });
  await dlg.getByRole("textbox", { name: "Width" }).fill("120");
  await dlg.getByRole("textbox", { name: "Height" }).fill("80");
  await dlg.getByRole("button", { name: "Create" }).click();
  await expect(page.getByRole("tab", { name: /Untitled/ })).toBeVisible();

  // Add a second layer filled with foreground color so frames visibly differ.
  await page.keyboard.press("Control+Shift+n");
  await page.keyboard.press("Alt+Backspace");

  // Open Window ▸ Timeline and start a Frame Animation.
  await menu(page, "Window", "Timeline");
  const tl = page.locator('[data-panel="timeline"]');
  await expect(tl).toBeVisible();
  await tl.getByRole("button", { name: "Create Frame Animation" }).click();

  const list = tl.getByRole("list", { name: "Animation frames" });
  await expect(list.getByRole("listitem")).toHaveCount(1);

  // Duplicate frame 1 -> frame 2, change delay, then tween 2 intermediate frames -> 4 frames total.
  await tl.getByRole("button", { name: "Duplicate selected frame" }).click();
  await expect(list.getByRole("listitem")).toHaveCount(2);

  await list.getByRole("combobox", { name: "Frame 2 delay" }).selectOption("200");
  await tl.getByRole("button", { name: "Tween frames" }).click();
  await tl.getByRole("button", { name: "Apply Tween" }).click();
  await expect(list.getByRole("listitem")).toHaveCount(4);

  // Start and pause playback without errors.
  await tl.getByRole("button", { name: "Play animation" }).click();
  await expect(tl.getByRole("button", { name: "Pause animation" })).toBeVisible();
  await tl.getByRole("button", { name: "Pause animation" }).click();

  // Export Animated GIF and inspect header magic.
  const download = page.waitForEvent("download");
  await tl.getByRole("button", { name: "Export GIF…" }).click();
  const file = await download;
  const { readFileSync } = await import("node:fs");
  const bytes = readFileSync(await file.path());
  expect(bytes.subarray(0, 6).toString("ascii")).toBe("GIF89a");
  expect(bytes.length).toBeGreaterThan(200);
});
