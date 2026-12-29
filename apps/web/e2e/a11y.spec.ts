import { createRequire } from "node:module";
import { expect, test, type Page } from "@playwright/test";

// Automated rules only: they find missing names, low contrast and small targets, and say nothing about whether the
// editor is pleasant to use with a keyboard or a screen reader.
const AXE = createRequire(import.meta.url).resolve("axe-core/axe.min.js");
const RULES = ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"];

// The policy of a real deployment refuses the scanner. production.spec.ts checks the policy.
test.use({ bypassCSP: true });

async function violations(page: Page): Promise<string[]> {
  await page.addScriptTag({ path: AXE });
  return page.evaluate(async (tags) => {
    const axe = (window as unknown as { axe: { run(root: Document, o: object): Promise<{ violations: { id: string; nodes: { target: unknown[]; failureSummary?: string }[] }[] }> } }).axe;
    const { violations: found } = await axe.run(document, { runOnly: tags });
    return found.flatMap((v) => v.nodes.map((n) => `${v.id}: ${n.target.join(" ")} ${n.failureSummary ?? ""}`));
  }, RULES);
}

for (const [name, viewport] of [["desktop", { width: 1440, height: 900 }], ["phone", { width: 390, height: 844 }]] as const) {
  test(`no automated accessibility violations on ${name}`, async ({ page }) => {
    await page.setViewportSize(viewport);
    await page.goto("/");
    await expect(page.getByRole("button", { name: "New…" })).toBeEnabled();
    expect(await violations(page), "start screen").toEqual([]);

    await page.getByRole("button", { name: "New…" }).click();
    await expect(page.getByRole("dialog")).toBeVisible();
    expect(await violations(page), "new document dialog").toEqual([]);
  });
}

test("the color buttons are large enough and do not cover each other", async ({ page }) => {
  await page.goto("/");
  await expect(page.getByRole("button", { name: "New…" })).toBeEnabled();
  const boxes = await Promise.all(
    ["Swap colors", "Foreground color", "Background color", "Default colors"].map(async (name) => {
      const box = await page.getByRole("button", { name, exact: true }).boundingBox();
      if (!box) throw new Error(`${name} is not visible`);
      expect(box.width, name).toBeGreaterThanOrEqual(24);
      expect(box.height, name).toBeGreaterThanOrEqual(24);
      return { name, ...box };
    }),
  );
  for (const a of boxes) {
    for (const b of boxes.filter((o) => o !== a)) {
      const apart = a.x + a.width <= b.x || b.x + b.width <= a.x || a.y + a.height <= b.y || b.y + b.height <= a.y;
      expect(apart, `${a.name} covers ${b.name}`).toBe(true);
    }
  }
});
