import { defineConfig, devices } from "@playwright/test";

// End-to-end tests run against the production build served by `vite preview`,
// or against any deployment when RV_E2E_BASE_URL is set (e.g. the public site).
const external = process.env.RV_E2E_BASE_URL;
const baseURL = external ?? "http://127.0.0.1:4173";
const CROSS_BROWSER = /(editor|color|retouch|channels|structure|type|warp|presets|merge|timeline|samples|seo|select-mask|camera-raw|actions|filters|tonal|brushes|image-ops|modes|proof|threads|production)\.spec\.ts/;

export default defineConfig({
  testDir: "e2e",
  timeout: 60_000,
  expect: { timeout: 15_000 },
  fullyParallel: false,
  workers: 1,
  retries: process.env.CI ? 1 : 0,
  reporter: process.env.CI ? [["list"], ["html", { open: "never" }]] : "list",
  use: {
    baseURL,
    trace: "retain-on-failure",
    viewport: { width: 1440, height: 900 },
  },
  projects: [
    // Default Chromium: no WebGPU adapter, so the CPU renderer is exercised.
    { name: "chromium", testIgnore: /gpu\.spec\.ts/, use: { ...devices["Desktop Chrome"], viewport: { width: 1440, height: 900 } } },
    // WebGPU on SwiftShader (software Vulkan), which needs no GPU. The
    // Vulkan flags give the compositor a backing for WebGPU canvas swap
    // chains; without them headless Chromium loses the device on present.
    {
      name: "chromium-webgpu",
      testMatch: /gpu\.spec\.ts/,
      use: {
        ...devices["Desktop Chrome"],
        viewport: { width: 1440, height: 900 },
        launchOptions: { args: ["--enable-unsafe-webgpu", "--enable-features=Vulkan", "--use-vulkan=swiftshader", "--use-angle=swiftshader"] },
      },
    },
    // Gecko and WebKit run the editor, color, threads and deployment tests
    // (their headless builds have no WebGPU adapter).
    { name: "firefox", testMatch: CROSS_BROWSER, use: { ...devices["Desktop Firefox"], viewport: { width: 1440, height: 900 } } },
    { name: "webkit", testMatch: CROSS_BROWSER, use: { ...devices["Desktop Safari"], viewport: { width: 1440, height: 900 } } },
  ],
  webServer: external
    ? undefined
    : {
        // CI serves the build that the web-build job uploaded.
        command: `${process.env.RV_E2E_PREBUILT ? "" : "npx vite build && "}npx vite preview --host 127.0.0.1 --port 4173 --strictPort`,
        url: "http://127.0.0.1:4173",
        reuseExistingServer: false,
        timeout: 60_000,
      },
});
