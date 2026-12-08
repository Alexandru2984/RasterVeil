import { expect, test } from "@playwright/test";
import { readFileSync } from "node:fs";

// Full account + cloud round trip against a real rasterveil-api.
// Opt-in: run the API with EMAIL_TRANSPORT=log, write its log to a file and
// set RV_E2E_API_LOG to that path (see docs/development.md).
const apiLog = process.env.RV_E2E_API_LOG;
test.skip(!apiLog, "RV_E2E_API_LOG not set (needs a running API)");

async function tokenFor(email: string, marker: string): Promise<string> {
  for (let i = 0; i < 50; i++) {
    const log = readFileSync(apiLog ?? "", "utf8");
    // Message bodies span several lines; search after the last mention of the address.
    const at = log.lastIndexOf(email);
    const m = at >= 0 ? new RegExp(`${marker}([A-Za-z0-9_-]+)`).exec(log.slice(at)) : null;
    if (m?.[1]) return m[1];
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error(`no ${marker} email for ${email}`);
}

test("registers, verifies, signs in and keeps cloud versions", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(e.message));
  const email = `e2e-${Date.now()}@example.com`;
  const password = "e2e password long enough";

  await page.goto("/");
  await page.getByRole("button", { name: "Local only · Sign in" }).click();
  const dlg = page.getByRole("dialog", { name: "Account" });
  await dlg.getByRole("tab", { name: "Create account" }).click();
  await dlg.getByLabel("Email").fill(email);
  await dlg.getByLabel("Display name").fill("E2E");
  await dlg.getByLabel("Password", { exact: true }).fill(password);
  await dlg.getByLabel("Confirm password").fill(password);
  await dlg.getByRole("button", { name: "Create account" }).click();
  await expect(dlg.getByText(/Check your inbox/)).toBeVisible();

  const token = await tokenFor(email, "#verify-email=");
  await page.goto(`/#verify-email=${token}`);
  const verify = page.getByRole("dialog", { name: "Verify Email" });
  await expect(verify.getByText(/confirmed|verified/i)).toBeVisible();
  // The token is removed from the address bar after it is read.
  expect(new URL(page.url()).hash).toBe("");
  await page.keyboard.press("Escape");

  await page.getByRole("button", { name: "Local only · Sign in" }).click();
  const signin = page.getByRole("dialog", { name: "Account" });
  await signin.getByLabel("Email").fill(email);
  await signin.getByLabel("Password").fill(password);
  await signin.getByRole("button", { name: "Sign in" }).click();
  await expect(signin.getByRole("tab", { name: "Profile" })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("button", { name: "E2E" })).toBeVisible();

  await page.getByRole("button", { name: "New…" }).click();
  const nd = page.getByRole("dialog", { name: "New Document" });
  await nd.getByRole("button", { name: "Create" }).click();
  for (const version of [1, 2]) {
    await page.getByRole("menuitem", { name: "File" }).click();
    await page.getByRole("menuitem", { name: "Save to Cloud", exact: true }).click();
    await expect(page.getByText(`(version ${version})`)).toBeVisible();
  }

  await page.getByRole("button", { name: "E2E" }).click();
  const acct = page.getByRole("dialog", { name: "Account" });
  await acct.getByRole("tab", { name: "Cloud" }).click();
  await expect(acct.getByText(/v2 ·/)).toBeVisible();
  expect(errors).toEqual([]);
});
