// Multithreaded WebAssembly engine. The preview server, like production, is
// cross-origin isolated, so the engine can run a pool of worker threads on
// shared memory; `?threads=1` selects the single-threaded build. Parallel
// work is split so that results do not depend on the thread count: both
// builds must export byte-identical images.

import { expect, test, type Page } from "@playwright/test";
import { REPORT_ONLY } from "./console";

async function open(page: Page, query: string, errors: string[]) {
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => {
    if (m.type() === "error" && !/api\/v1|Failed to load resource/.test(m.text()) && !REPORT_ONLY.test(m.text())) errors.push(m.text());
  });
  await page.goto(`/${query}`);
  await expect(page.getByRole("button", { name: "New…" })).toBeEnabled();
}

async function threadsLine(page: Page): Promise<string> {
  await page.getByRole("menuitem", { name: "Help" }).click();
  await page.getByRole("menuitem", { name: /About/ }).click();
  const about = page.getByRole("dialog", { name: "About RasterVeil" });
  const text = (await about.getByTestId("engine-threads").textContent()) ?? "";
  await about.getByRole("button", { name: "Close" }).first().click();
  await expect(about).toBeHidden();
  return text;
}

/** 1500 × 1000: several composite tiles and two filter chunks wide. */
async function openTestImage(page: Page) {
  const b64 = await page.evaluate(async () => {
    const c = new OffscreenCanvas(1500, 1000);
    const g = c.getContext("2d")!;
    const lg = g.createLinearGradient(0, 0, 1500, 1000);
    lg.addColorStop(0, "#1d4ed8");
    lg.addColorStop(0.5, "rgba(250, 204, 21, 0.6)");
    lg.addColorStop(1, "#dc2626");
    g.fillStyle = lg;
    g.fillRect(0, 0, 1500, 900);
    g.fillStyle = "rgba(16, 185, 129, 0.5)";
    g.beginPath();
    g.arc(750, 500, 380, 0, Math.PI * 2);
    g.fill();
    g.fillStyle = "#111827";
    for (let i = 0; i < 1500; i += 40) g.fillRect(i, 920, 20, 60);
    const blob = await c.convertToBlob({ type: "image/png" });
    const bytes = new Uint8Array(await blob.arrayBuffer());
    let s = "";
    for (const b of bytes) s += String.fromCharCode(b);
    return btoa(s);
  });
  const chooser = page.waitForEvent("filechooser");
  await page.keyboard.press("Control+o");
  await (await chooser).setFiles({ name: "threads.png", mimeType: "image/png", buffer: Buffer.from(b64, "base64") });
  await expect(page.getByRole("tab", { name: /threads\.png/ })).toBeVisible();
}

async function applyFilter(page: Page, submenu: string, item: string, title: string) {
  await page.getByRole("menuitem", { name: "Filter" }).click();
  await page.getByRole("menuitem", { name: submenu, exact: true }).click();
  await page.getByRole("menuitem", { name: item }).click();
  const dlg = page.getByRole("dialog", { name: title });
  await expect(dlg.getByRole("button", { name: "OK" })).toBeEnabled();
  await dlg.getByRole("button", { name: "OK" }).click();
  await expect(dlg).toBeHidden();
  await expect(page.getByRole("list", { name: "History states" }).getByRole("button", { name: title })).toHaveAttribute("aria-current", "step");
}

async function exportPng(page: Page): Promise<Buffer> {
  await page.getByRole("menuitem", { name: "File" }).click();
  await page.getByRole("menuitem", { name: "Export As…" }).click();
  const dlg = page.getByRole("dialog", { name: "Export As" });
  const download = page.waitForEvent("download");
  await dlg.getByRole("button", { name: "Export" }).click();
  const { readFileSync } = await import("node:fs");
  return readFileSync(await (await download).path());
}

test("runs multithreaded when isolated and matches the single-threaded engine", async ({ browser }) => {
  test.setTimeout(120_000);
  const images: Buffer[] = [];
  for (const [query, expected] of [
    ["?threads=4", /^4 worker threads \(multithreaded WebAssembly\)$/],
    ["?threads=1", /^1 \(single-threaded WebAssembly: one thread requested\)$/],
  ] as const) {
    const page = await browser.newPage();
    const errors: string[] = [];
    await open(page, query, errors);
    expect(await page.evaluate(() => crossOriginIsolated)).toBe(true);
    expect(await threadsLine(page)).toMatch(expected);
    await openTestImage(page);
    await applyFilter(page, "Blur", "Gaussian Blur…", "Gaussian Blur");
    await applyFilter(page, "Sharpen", "Unsharp Mask…", "Unsharp Mask");
    images.push(await exportPng(page));
    expect(errors, errors.join("\n")).toEqual([]);
    await page.close();
  }
  expect(images[0]!.length).toBeGreaterThan(1000);
  expect(images[0]!.equals(images[1]!)).toBe(true);
});
