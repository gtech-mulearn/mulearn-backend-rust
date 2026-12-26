// Logs every persona in through the dashboard's own login form (the authserver checks the password, mulearn-api
// forwards the call) and saves each browser state for the tests. Writes out/logins.json: who got in, how long the
// login took and every API call it made.
import { chromium, type FullConfig, type Page } from "@playwright/test";
import { type Bucket, blocked, emptyBucket, isolate, record } from "./lib/record";
import { login } from "./lib/login";
import { passwordOf, personas, statePath, writeOut } from "./lib/personas";
import fs from "node:fs";

// A learner with no interests is sent to /onboarding/interests on every page (the dashboard's OnboardingGuard). The
// persona finishes it the way a person does: "I know what I want", one pathway, one goal; this is also the test of
// the onboarding flow (its two POSTs go to mulearn-api).
async function completeOnboarding(page: Page): Promise<void> {
  await page.getByRole("button", { name: "I know what I want" }).click();
  const arrow = page.locator("button.w-14.h-14.rounded-full");
  for (const heading of [/which one feels/i, /long-\s*term tech goal/i]) {
    await page.getByRole("heading", { name: heading }).waitFor();
    await page.getByRole("button").filter({ hasText: /\w{3,}/ }).first().click();
    await arrow.click();
  }
  await page.waitForURL((u) => !u.pathname.startsWith("/onboarding"), { timeout: 30_000 });
}

export default async function globalSetup(config: FullConfig): Promise<void> {
  if (process.env.E2E_SKIP_LOGIN === "1") return;
  const front = config.projects[0].use.baseURL as string;
  const browser = await chromium.launch();
  const results = [];
  for (const p of personas()) {
    const password = passwordOf(p);
    if (p.missing || !p.muid || !password) {
      results.push({ key: p.key, ok: false, reason: p.missing ? "no account holds this role" : "no password" });
      continue;
    }
    fs.rmSync(statePath(p.key), { force: true });
    const context = await browser.newContext({ baseURL: front });
    await isolate(context);
    const page = await context.newPage();
    let bucket: Bucket = emptyBucket();
    record(page, () => bucket);
    const started = Date.now();
    try {
      const landed = await login(page, p.muid, password);
      const loginMs = Date.now() - started;
      let onboarding: { ok: boolean; ms: number; error?: string } | undefined;
      if (landed.startsWith("/onboarding/interests")) {
        const t = Date.now();
        try {
          await completeOnboarding(page);
          onboarding = { ok: true, ms: Date.now() - t };
        } catch (err) {
          onboarding = { ok: false, ms: Date.now() - t, error: String(err).slice(0, 300) };
          await page.screenshot({ path: `out/logins/${p.key}-onboarding.png` }).catch(() => undefined);
        }
      }
      await context.storageState({ path: statePath(p.key) });
      results.push({ key: p.key, ok: true, ms: loginMs, landed, onboarding, ...bucket });
    } catch (err) {
      const shot = `logins/${p.key}-failed.png`;
      await page.screenshot({ path: `out/${shot}` }).catch(() => undefined);
      results.push({ key: p.key, ok: false, reason: String(err).slice(0, 300), screenshot: shot, ...bucket });
    }
    bucket = emptyBucket();
    await context.close();
  }
  await browser.close();
  writeOut("logins.json", { results, blocked: [...new Set(blocked)] });
}
