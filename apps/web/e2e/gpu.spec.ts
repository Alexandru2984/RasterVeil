// WebGPU renderer end to end. Runs in the "chromium-webgpu" project, whose
// browser is started with --enable-unsafe-webgpu: on machines without a
// GPU Chromium provides its SwiftShader (software) WebGPU adapter, which
// exercises the same code paths. The editor does not use software adapters
// unless the page address has ?gpu=software, which these tests add.
// Timings from this project say nothing about GPU performance.

import { expect, test, type Page } from "@playwright/test";
import { REPORT_ONLY } from "./console";

const errors: string[] = [];

test.beforeEach(async ({ page }) => {
  errors.length = 0;
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => {
    if (m.type() === "error" && !/api\/v1|Failed to load resource/.test(m.text()) && !REPORT_ONLY.test(m.text())) errors.push(m.text());
  });
});

test.afterEach(() => {
  expect(errors, errors.join("\n")).toEqual([]);
});

async function open(page: Page, query = "?gpu=software") {
  await page.goto(`/${query}`);
  await expect(page.getByRole("button", { name: "New…" })).toBeEnabled();
}

const badge = (page: Page) => page.getByTestId("renderer-badge");

/** Opens a generated PNG with gradients, transparency and hard edges. */
async function openTestImage(page: Page) {
  const b64 = await page.evaluate(async () => {
    const c = new OffscreenCanvas(640, 480);
    const g = c.getContext("2d")!;
    const lg = g.createLinearGradient(0, 0, 640, 480);
    lg.addColorStop(0, "#1d4ed8");
    lg.addColorStop(0.5, "rgba(250, 204, 21, 0.6)");
    lg.addColorStop(1, "#dc2626");
    g.fillStyle = lg;
    g.fillRect(0, 0, 640, 400);
    g.fillStyle = "rgba(16, 185, 129, 0.5)";
    g.beginPath();
    g.arc(320, 240, 150, 0, Math.PI * 2);
    g.fill();
    g.fillStyle = "#111827";
    for (let i = 0; i < 640; i += 32) g.fillRect(i, 420, 16, 40);
    const blob = await c.convertToBlob({ type: "image/png" });
    const bytes = new Uint8Array(await blob.arrayBuffer());
    let s = "";
    for (const b of bytes) s += String.fromCharCode(b);
    return btoa(s);
  });
  const chooser = page.waitForEvent("filechooser");
  await page.keyboard.press("Control+o");
  await (await chooser).setFiles({ name: "gpu-test.png", mimeType: "image/png", buffer: Buffer.from(b64, "base64") });
  await expect(page.getByRole("tab", { name: /gpu-test\.png/ })).toBeVisible();
}

async function stroke(page: Page, from: [number, number], to: [number, number]) {
  const box = await page.getByTestId("viewport").boundingBox();
  if (!box) throw new Error("no viewport");
  const cx = box.x + box.width / 2;
  const cy = box.y + box.height / 2;
  await page.mouse.move(cx + from[0], cy + from[1]);
  await page.mouse.down();
  for (let i = 1; i <= 12; i++) await page.mouse.move(cx + from[0] + ((to[0] - from[0]) * i) / 12, cy + from[1] + ((to[1] - from[1]) * i) / 12);
  await page.mouse.up();
}

/** Screenshot of the canvas area once two consecutive captures agree. */
async function settledFrame(page: Page): Promise<Buffer> {
  const box = await page.getByTestId("render-canvas").boundingBox();
  if (!box) throw new Error("no render canvas");
  const clip = { x: Math.round(box.x), y: Math.round(box.y), width: Math.floor(box.width), height: Math.floor(box.height) };
  let prev = await page.screenshot({ clip });
  for (let i = 0; i < 40; i++) {
    await page.waitForTimeout(150);
    const next = await page.screenshot({ clip });
    if (next.equals(prev)) return next;
    prev = next;
  }
  throw new Error("the canvas did not settle");
}

/** Pixels whose channels differ by more than `tol`, decoded in the page. */
async function differingPixels(page: Page, a: Buffer, b: Buffer, tol: number): Promise<{ n: number; total: number; max: number }> {
  return page.evaluate(
    async ([a64, b64, t]) => {
      const decode = async (s: string) => {
        const bytes = Uint8Array.from(atob(s), (ch) => ch.charCodeAt(0));
        const bmp = await createImageBitmap(new Blob([bytes], { type: "image/png" }));
        const c = new OffscreenCanvas(bmp.width, bmp.height);
        const g = c.getContext("2d")!;
        g.drawImage(bmp, 0, 0);
        return g.getImageData(0, 0, bmp.width, bmp.height).data;
      };
      const [x, y] = await Promise.all([decode(a64), decode(b64)]);
      if (x.length !== y.length) return { n: -1, total: 0, max: 255 };
      let n = 0;
      let max = 0;
      for (let i = 0; i < x.length; i += 4) {
        const d = Math.max(Math.abs(x[i] - y[i]), Math.abs(x[i + 1] - y[i + 1]), Math.abs(x[i + 2] - y[i + 2]));
        max = Math.max(max, d);
        if (d > t) n++;
      }
      return { n, total: x.length / 4, max };
    },
    [a.toString("base64"), b.toString("base64"), tol] as const,
  );
}

async function buildScene(page: Page) {
  await openTestImage(page);
  await page.keyboard.press("Control+Shift+n");
  await expect(page.getByRole("tree", { name: "Layers" }).getByText("Layer 1")).toBeVisible();
  await page.keyboard.press("b");
  await stroke(page, [-150, -80], [150, 90]);
  await stroke(page, [-150, 90], [150, -80]);
  await page.getByLabel("Layer blend mode").selectOption("multiply");
  await page.getByRole("textbox", { name: "Layer opacity" }).fill("70");
  await page.getByRole("textbox", { name: "Layer opacity" }).press("Enter");
}

async function setRenderer(page: Page, label: "WebGPU when available" | "CPU only") {
  await page.getByRole("menuitem", { name: "Edit" }).click();
  await page.getByRole("menuitem", { name: /Preferences/ }).click();
  const dlg = page.getByRole("dialog", { name: "Preferences" });
  await dlg.getByRole("radio", { name: label }).click();
  await dlg.getByRole("button", { name: "Done" }).click();
}

test("presents through WebGPU and matches the CPU renderer", async ({ page }) => {
  await open(page);
  await expect(badge(page)).toHaveText("WebGPU");
  await buildScene(page);
  await expect(badge(page)).toHaveText("WebGPU");
  const gpu = await settledFrame(page);

  await setRenderer(page, "CPU only");
  await expect(badge(page)).toHaveText("CPU");
  const cpu = await settledFrame(page);

  // The view is zoomed to fit (bilinear sampling): the GPU shader rounds
  // like the CPU renderer, so at most a few pixels differ by one step.
  const d = await differingPixels(page, gpu, cpu, 2);
  test.info().annotations.push({ type: "frame difference", description: `${d.n}/${d.total} pixels differ by more than 2 (max ${d.max})` });
  expect(d.n, `${d.n}/${d.total} pixels differ (max ${d.max})`).toBeLessThanOrEqual(d.total / 1000);

  await setRenderer(page, "WebGPU when available");
  await expect(badge(page)).toHaveText("WebGPU");
  const again = await settledFrame(page);
  expect((await differingPixels(page, gpu, again, 0)).n).toBe(0);
});

test("converts non-sRGB documents for display like the CPU renderer", async ({ page }) => {
  await open(page);
  await buildScene(page);
  await expect(badge(page)).toHaveText("WebGPU");
  const gpuSrgb = await settledFrame(page);
  await setRenderer(page, "CPU only");
  const cpuSrgb = await settledFrame(page);

  // Assigning Display P3 keeps the pixel values; the canvas then shows
  // them converted to sRGB.
  await page.getByRole("menuitem", { name: "Image" }).click();
  await page.getByRole("menuitem", { name: "Color Space…" }).click();
  const dlg = page.getByRole("dialog", { name: "Color Space" });
  await dlg.getByLabel("Working space").selectOption("display-p3");
  await dlg.getByRole("radio", { name: "Assign only" }).click();
  await dlg.getByRole("button", { name: "OK" }).click();
  await expect(page.getByRole("list", { name: "History states" }).getByRole("button", { name: "Assign Color Space" })).toHaveAttribute("aria-current", "step");
  const cpuP3 = await settledFrame(page);
  await setRenderer(page, "WebGPU when available");
  await expect(badge(page)).toHaveText("WebGPU");
  const gpuP3 = await settledFrame(page);

  const shown = await differingPixels(page, gpuSrgb, gpuP3, 2);
  expect(shown.n, "the P3 document is displayed converted").toBeGreaterThan(shown.total / 10);
  // Both renderers use the same integer conversion. A one-step difference
  // in a bilinear sample can grow where the conversion darkens a channel,
  // so compare the counts of differing pixels with and without it.
  const before = await differingPixels(page, gpuSrgb, cpuSrgb, 1);
  const after = await differingPixels(page, gpuP3, cpuP3, 1);
  test.info().annotations.push({ type: "frame difference", description: `sRGB ${before.n}, P3 ${after.n} of ${after.total} pixels differ by more than 1 (max ${before.max}, ${after.max})` });
  expect(after.n).toBeLessThanOrEqual(Math.max(before.n * 2, after.total / 1000));
});

test("shows Duotone inks through WebGPU like the CPU renderer", async ({ page }) => {
  await open(page);
  await openTestImage(page);
  await page.getByRole("menuitem", { name: "Image" }).click();
  await page.getByRole("menuitem", { name: "Mode", exact: true }).click();
  await page.getByRole("menuitem", { name: "Grayscale" }).click();
  await page.getByRole("dialog", { name: "Grayscale" }).getByRole("button", { name: "Discard" }).click();
  const history = page.getByRole("list", { name: "History states" });
  await expect(history.getByRole("button", { name: "Grayscale", exact: true })).toHaveAttribute("aria-current", "step");
  await expect(badge(page)).toHaveText("WebGPU");
  const gray = await settledFrame(page);

  await page.getByRole("menuitem", { name: "Image" }).click();
  await page.getByRole("menuitem", { name: "Mode", exact: true }).click();
  await page.getByRole("menuitem", { name: "Duotone…" }).click();
  const duo = page.getByRole("dialog", { name: "Duotone Options" });
  await duo.getByRole("combobox", { name: "Type" }).selectOption({ label: "Tritone" });
  await duo.getByRole("button", { name: "OK" }).click();
  await expect(history.getByRole("button", { name: "Duotone", exact: true })).toHaveAttribute("aria-current", "step");
  await expect(badge(page)).toHaveText("WebGPU");
  const gpu = await settledFrame(page);
  const tinted = await differingPixels(page, gray, gpu, 8);
  expect(tinted.n, "the inks tint the image").toBeGreaterThan(tinted.total / 10);

  await setRenderer(page, "CPU only");
  await expect(badge(page)).toHaveText("CPU");
  const cpu = await settledFrame(page);
  const d = await differingPixels(page, gpu, cpu, 2);
  test.info().annotations.push({ type: "frame difference", description: `${d.n}/${d.total} pixels differ by more than 2 (max ${d.max})` });
  expect(d.n, `${d.n}/${d.total} pixels differ (max ${d.max})`).toBeLessThanOrEqual(d.total / 1000);
});

async function loseDevice(page: Page) {
  await page.getByRole("menuitem", { name: "Help" }).click();
  await page.getByRole("menuitem", { name: /About/ }).click();
  const about = page.getByRole("dialog", { name: "About RasterVeil" });
  await about.getByRole("button", { name: "Test GPU recovery" }).click();
  await about.getByRole("button", { name: "Close" }).first().click();
  await expect(about).toBeHidden();
}

test("recovers from a lost GPU device and falls back to the CPU", async ({ page }) => {
  await open(page);
  await buildScene(page);
  await expect(badge(page)).toHaveText("WebGPU");
  const before = await settledFrame(page);

  // A device loss re-initializes WebGPU on the same canvas; the document
  // is recomposited from the CPU-side source of truth.
  await loseDevice(page);
  await page.waitForTimeout(1500);
  await expect(badge(page)).toHaveText("WebGPU");
  const recovered = await settledFrame(page);
  expect((await differingPixels(page, before, recovered, 0)).n).toBe(0);

  // Repeated losses: after a bounded number of re-initializations the
  // viewport gets a new canvas and continues on the CPU renderer.
  for (let i = 0; i < 4 && (await badge(page).textContent()) !== "CPU"; i++) {
    await loseDevice(page);
    await page.waitForTimeout(1500);
  }
  await expect(badge(page)).toHaveText("CPU");
  await expect(page.getByText(/The GPU renderer stopped/)).toBeVisible();
  // Dismiss the notices (they overlap the canvas in the capture).
  while ((await page.getByRole("button", { name: "Dismiss" }).count()) > 0) await page.getByRole("button", { name: "Dismiss" }).first().click();
  const cpu = await settledFrame(page);
  const d = await differingPixels(page, before, cpu, 2);
  expect(d.n, `${d.n}/${d.total} pixels differ (max ${d.max})`).toBeLessThanOrEqual(d.total / 1000);
  // Editing keeps working on the CPU path.
  await stroke(page, [-100, 0], [100, 0]);
  await expect(page.getByRole("list", { name: "History states" }).getByRole("button", { name: "Brush Tool", exact: true }).last()).toHaveAttribute("aria-current", "step");
});

async function applyGaussianBlur(page: Page) {
  await page.getByRole("menuitem", { name: "Filter" }).click();
  await page.getByRole("menuitem", { name: "Blur", exact: true }).click();
  await page.getByRole("menuitem", { name: "Gaussian Blur…" }).click();
  const dlg = page.getByRole("dialog", { name: "Gaussian Blur" });
  await expect(dlg.getByRole("button", { name: "OK" })).toBeEnabled();
  await dlg.getByRole("button", { name: "OK" }).click();
  await expect(dlg).toBeHidden();
  await expect(page.getByRole("list", { name: "History states" }).getByRole("button", { name: "Gaussian Blur" })).toHaveAttribute("aria-current", "step");
}

/** GPU work counters from Help ▸ About. */
async function gpuWork(page: Page): Promise<{ filterChunks: number; histograms: number; thumbnails: number }> {
  await page.getByRole("menuitem", { name: "Help" }).click();
  await page.getByRole("menuitem", { name: /About/ }).click();
  const about = page.getByRole("dialog", { name: "About RasterVeil" });
  const text = (await about.getByTestId("gpu-work").textContent()) ?? "";
  await about.getByRole("button", { name: "Close" }).first().click();
  await expect(about).toBeHidden();
  const n = (re: RegExp) => Number(re.exec(text)?.[1] ?? -1);
  return { filterChunks: n(/(\d+) filter chunk/), histograms: n(/(\d+) histogram/), thumbnails: n(/(\d+) thumbnail/) };
}

/** The histogram panel's statistics once they stop changing and differ from `previous`. */
async function histogramStats(page: Page, previous: string | null): Promise<string> {
  const panel = page.locator("section", { has: page.getByRole("button", { name: "Histogram", exact: false }) });
  const stats = panel.locator("dl");
  let last = "";
  await expect
    .poll(async () => {
      const now = (await stats.textContent()) ?? "";
      const settled = now === last && now !== "" && now !== previous;
      last = now;
      return settled;
    }, { intervals: [500] })
    .toBe(true);
  return last;
}

test("filters, the histogram and thumbnails run on the GPU and match the CPU", async ({ page }) => {
  await open(page);
  await buildScene(page);
  await expect(badge(page)).toHaveText("WebGPU");
  await page.getByRole("menuitem", { name: "Window" }).click();
  await page.getByRole("menuitem", { name: "Histogram" }).click();
  await page.getByRole("button", { name: "Histogram" }).click();
  const original = await histogramStats(page, null);

  await applyGaussianBlur(page);
  const gpuStats = await histogramStats(page, original);
  const work = await gpuWork(page);
  expect(work.filterChunks).toBeGreaterThan(0);
  expect(work.histograms).toBeGreaterThan(0);
  expect(work.thumbnails).toBeGreaterThan(0);
  const gpuFrame = await settledFrame(page);

  // The GPU-filtered pixels, presented by the CPU renderer.
  await setRenderer(page, "CPU only");
  await expect(badge(page)).toHaveText("CPU");
  const gpuPixels = await settledFrame(page);
  const r = await differingPixels(page, gpuFrame, gpuPixels, 2);
  expect(r.n, `${r.n}/${r.total} pixels differ (max ${r.max})`).toBeLessThanOrEqual(r.total / 1000);

  // The same filter computed on the CPU.
  await page.keyboard.press("Control+z");
  expect(await histogramStats(page, gpuStats)).toBe(original);
  await applyGaussianBlur(page);
  const cpuStats = await histogramStats(page, original);
  const cpuPixels = await settledFrame(page);
  const d = await differingPixels(page, gpuPixels, cpuPixels, 1);
  test.info().annotations.push({ type: "GPU vs CPU filter", description: `${d.n}/${d.total} pixels differ by more than 1 (max ${d.max})` });
  expect(d.n, `${d.n}/${d.total} pixels differ (max ${d.max})`).toBe(0);
  expect(cpuStats).toBe(gpuStats);
});

test("the renderer=cpu address parameter forces the CPU renderer", async ({ page }) => {
  await open(page, "?gpu=software&renderer=cpu");
  await expect(badge(page)).toHaveText("CPU");
});

test("a software WebGPU adapter is not used by default", async ({ page }) => {
  await open(page, "");
  await expect(badge(page)).toHaveText("CPU");
  await expect(badge(page)).toHaveAttribute("title", /software rasterizer/);
});
