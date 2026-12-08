import { test } from "@playwright/test";

// Not part of CI assertions: produces a reference screenshot for manual review.
test("@screenshot editor overview", async ({ page }) => {
  test.skip(!process.env.RV_SCREENSHOT, "set RV_SCREENSHOT=path to capture");
  await page.goto("/");
  await page.getByRole("button", { name: "New…" }).click();
  await page.getByRole("dialog", { name: "New Document" }).getByRole("button", { name: "Create" }).click();
  await page.getByRole("tab", { name: /Untitled/ }).waitFor();
  await page.waitForTimeout(300);
  await page.keyboard.press("b");
  const box = await page.getByTestId("viewport").boundingBox();
  if (box) {
    await page.mouse.move(box.x + box.width * 0.3, box.y + box.height * 0.4);
    await page.mouse.down();
    for (let i = 0; i < 30; i++) await page.mouse.move(box.x + box.width * (0.3 + i * 0.012), box.y + box.height * (0.4 + Math.sin(i / 4) * 0.1));
    await page.mouse.up();
  }
  await page.waitForTimeout(800);
  await page.screenshot({ path: process.env.RV_SCREENSHOT ?? "overview.png" });
});
