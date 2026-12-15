import { expect, test } from "@playwright/test";
import { REPORT_ONLY } from "./console";

// Deployment checks that only make sense against the real server stack
// (NGINX headers, cross-origin isolation, service worker).
test.skip(!process.env.RV_E2E_BASE_URL, "RV_E2E_BASE_URL not set");

test("serves an isolated, CSP-clean app with a working engine and service worker", async ({ page }) => {
  const problems: string[] = [];
  page.on("console", (m) => {
    const text = m.text();
    if ((m.type() === "error" || /Content[- ]Security[- ]Policy|Refused to/.test(text)) && !REPORT_ONLY.test(text)) problems.push(text);
  });
  page.on("pageerror", (e) => problems.push(e.message));

  // The engine fetches its module from a worker; worker traffic is reported on the page.
  const wasmResponse = page.waitForResponse((r) => r.url().endsWith(".wasm"));
  const res = await page.goto("/");
  expect(res?.status()).toBe(200);
  const headers = res?.headers() ?? {};
  expect(headers["content-security-policy"]).toContain("'wasm-unsafe-eval'");
  expect(headers["cross-origin-embedder-policy"]).toBe("require-corp");

  await expect(page.getByRole("button", { name: "New…" })).toBeEnabled();
  expect(await page.evaluate(() => crossOriginIsolated)).toBe(true);

  // WASM is delivered with the right MIME type (required for streaming compilation).
  const wasmRes = await wasmResponse;
  expect(wasmRes.status()).toBe(200);
  expect(await wasmRes.headerValue("content-type")).toBe("application/wasm");
  expect(await wasmRes.headerValue("cache-control")).toContain("immutable");

  // The service worker installs and takes control after a reload.
  await page.evaluate(() => navigator.serviceWorker.ready.then(() => true));
  await page.reload();
  await expect(page.getByRole("button", { name: "New…" })).toBeEnabled();
  expect(await page.evaluate(() => Boolean(navigator.serviceWorker.controller))).toBe(true);

  expect(problems, problems.join("\n")).toEqual([]);
});
