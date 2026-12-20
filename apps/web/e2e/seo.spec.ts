import { expect, test } from "@playwright/test";
import { REPORT_ONLY } from "./console";

const PROD_CSP =
  "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' blob: data:; font-src 'self' data:; connect-src 'self'; worker-src 'self' blob:; manifest-src 'self'; media-src 'self' blob:; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

test("serves SEO metadata, structured data and web assets under production CSP", async ({ page, request }) => {
  const problems: string[] = [];
  page.on("pageerror", (e) => problems.push(e.message));
  page.on("console", (m) => {
    const text = m.text();
    if ((m.type() === "error" || /Content[- ]Security[- ]Policy|Refused to/.test(text)) && !/api\/v1|Failed to load resource/.test(text) && !REPORT_ONLY.test(text)) {
      problems.push(text);
    }
  });

  // Inject the exact production CSP header on the HTML document to guarantee
  // JSON-LD structured data never triggers a script-src violation.
  await page.route("/", async (route) => {
    const res = await route.fetch();
    await route.fulfill({
      response: res,
      headers: { ...res.headers(), "content-security-policy": PROD_CSP },
    });
  });

  await page.goto("/");
  await expect(page.getByRole("button", { name: "New…" })).toBeEnabled();

  await expect(page).toHaveTitle(/RasterVeil/);
  expect(await page.locator('link[rel="canonical"]').getAttribute("href")).toBe("https://rasterveil.micutu.com/");
  expect(await page.locator('meta[property="og:image"]').getAttribute("content")).toBe("https://rasterveil.micutu.com/og-image.png");
  expect(await page.locator('meta[name="twitter:card"]').getAttribute("content")).toBe("summary_large_image");

  const ldRaw = await page.locator('script[type="application/ld+json"]').textContent();
  expect(ldRaw).toBeTruthy();
  const ld = JSON.parse(ldRaw!) as { "@type": string; name: string; url: string; featureList: string[] };
  expect(ld["@type"]).toBe("WebApplication");
  expect(ld.name).toBe("RasterVeil");
  expect(ld.url).toBe("https://rasterveil.micutu.com/");
  expect(ld.featureList.length).toBeGreaterThanOrEqual(5);

  for (const path of [
    "/robots.txt",
    "/sitemap.xml",
    "/manifest.webmanifest",
    "/og-image.png",
    "/icon-192.png",
    "/icon-512.png",
    "/icon-maskable-512.png",
    "/apple-touch-icon.png",
  ]) {
    const r = await request.get(path);
    expect(r.status(), path).toBe(200);
    expect((await r.body()).byteLength, path).toBeGreaterThan(40);
  }

  const robots = await (await request.get("/robots.txt")).text();
  expect(robots).toContain("Sitemap: https://rasterveil.micutu.com/sitemap.xml");
  expect(robots).toContain("Disallow: /api/");

  const sitemap = await (await request.get("/sitemap.xml")).text();
  expect(sitemap).toContain("<loc>https://rasterveil.micutu.com/</loc>");

  expect(problems, problems.join("\n")).toEqual([]);
});
