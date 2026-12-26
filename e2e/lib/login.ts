// The dashboard's own login form: the authserver checks the password, mulearn-api forwards the call.
import type { Page } from "@playwright/test";

export async function login(page: Page, muid: string, password: string): Promise<string> {
  await page.goto("/login");
  await page.locator('input[name="emailOrMuid"]').fill(muid);
  await page.locator('input[name="password"]').fill(password);
  await page.getByRole("button", { name: "Sign in" }).click();
  await page.waitForURL((u) => !u.pathname.startsWith("/login"), { timeout: 30_000 });
  await page.waitForLoadState("networkidle", { timeout: 15_000 }).catch(() => undefined);
  return new URL(page.url()).pathname;
}
