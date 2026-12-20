import { expect, test } from "@playwright/test";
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

test("built-in sample documents open from Welcome and File ▸ Open Sample", async ({ page }) => {
  const layers = page.getByRole("tree", { name: "Layers" });
  // Open Poster Layout directly from Welcome screen.
  await page.getByRole("button", { name: /Poster Layout/ }).click();
  await expect(page.getByRole("tab", { name: /Poster Layout/ })).toBeVisible();
  await expect(layers.getByText("Headline")).toBeVisible();
  await expect(layers.getByText("Body Copy")).toBeVisible();

  // Open Tone & Color Study from File ▸ Open Sample.
  await page.getByRole("menuitem", { name: "File", exact: true }).click();
  await page.getByRole("menuitem", { name: "Open Sample", exact: true }).click();
  await page.getByRole("menuitem", { name: "Tone & Color Study" }).click();
  await expect(page.getByRole("tab", { name: /Tone & Color Study/ })).toBeVisible();
  await expect(layers.getByText("Color Patches")).toBeVisible();
  await expect(page.getByText(/960 × 640 · RGB Color · 16-bit/)).toBeVisible();

  // Open Panorama Stitch Pair from File ▸ Open Sample.
  await page.getByRole("menuitem", { name: "File", exact: true }).click();
  await page.getByRole("menuitem", { name: "Open Sample", exact: true }).click();
  await page.getByRole("menuitem", { name: "Panorama Stitch Pair" }).click();
  await expect(page.getByRole("tab", { name: /Panorama Stitch Pair/ })).toBeVisible();
  await expect(layers.getByText("Left Frame")).toBeVisible();
  await expect(layers.getByText("Right Frame")).toBeVisible();
});
