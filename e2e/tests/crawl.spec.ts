// Every dashboard page, opened as every persona (and logged out): did it render for those who may see it, did the
// others get turned away, and what did each page ask the API (status, time, upstream)? One file per persona in
// out/crawl/. Pages come from tools/e2e_pages.py (.auth/pages.json).
import { expect, test } from "@playwright/test";
import fs from "node:fs";
import path from "node:path";
import { login } from "../lib/login";
import { type Bucket, blocked, emptyBucket, isolate, record, settle } from "../lib/record";
import { AUTH_DIR, passwordOf, personas, statePath, writeOut } from "../lib/personas";

type PageEntry = { route: string; url?: string; skipped?: string };
const PAGES: PageEntry[] = JSON.parse(fs.readFileSync(path.join(AUTH_DIR, "pages.json"), "utf8"));
const ONLY = process.env.E2E_ONLY?.split(",");

// Texts the dashboard shows when a page breaks (error boundaries and the not-found page).
const BROKEN = [/something went wrong/i, /application error/i, /unhandled runtime error/i];

// Every persona with an account; one whose login failed in global setup (no saved state) is skipped at run time.
const who = [
  ...personas()
    .filter((p) => !p.missing)
    .map((p) => ({ key: p.key, state: statePath(p.key) as string | undefined, muid: p.muid, password: passwordOf(p) })),
  { key: "public", state: undefined, muid: undefined, password: undefined },
].filter((p) => !ONLY || ONLY.includes(p.key));

for (const persona of who) {
  test(`crawl as ${persona.key}`, async ({ browser }) => {
    test.skip(!!persona.state && !fs.existsSync(persona.state), "login failed in global setup (out/logins.json)");
    const context = await browser.newContext(persona.state ? { storageState: persona.state } : {});
    await isolate(context);
    const page = await context.newPage();
    let bucket: Bucket = emptyBucket();
    record(page, () => bucket);
    const rows = [];
    for (const entry of PAGES) {
      if (!entry.url) {
        rows.push({ route: entry.route, skipped: entry.skipped });
        continue;
      }
      bucket = emptyBucket();
      const started = Date.now();
      let navError: string | undefined;
      let status = 0;
      const open = async () => {
        await settle(page);
        const res = await page.goto(entry.url as string, { waitUntil: "domcontentloaded" });
        status = res?.status() ?? 0;
        await page.waitForLoadState("networkidle", { timeout: 20_000 }).catch(() => undefined);
        await settle(page);
      };
      let relogin = false;
      try {
        await open();
        // A signed-in persona sent to /login has lost its session (a guard refusal goes to ?unauthorized=true):
        // log in again and open the page once more, so the rest of the crawl still tests what the persona sees.
        if (persona.state && new URL(page.url()).pathname === "/login" && persona.muid && persona.password) {
          relogin = true;
          await login(page, persona.muid, persona.password);
          bucket = emptyBucket();
          await open();
        }
      } catch (err) {
        navError = String(err).slice(0, 300);
      }
      const final = new URL(page.url());
      const body = (await page.locator("body").innerText().catch(() => "")).slice(0, 4000);
      const turnedAway =
        final.pathname !== entry.url.split("?")[0] &&
        (final.pathname === "/login" || final.searchParams.get("unauthorized") === "true");
      const broken = BROKEN.some((re) => re.test(body));
      // Elsewhere: the page sent the persona on (a role's home, onboarding, a canonical URL) without refusing.
      const elsewhere = final.pathname.replace(/\/$/, "") !== entry.url.split("?")[0].replace(/\/$/, "");
      const lost = !!persona.state && final.pathname === "/login";
      const outcome = navError
        ? "error"
        : lost
          ? "session-lost"
          : broken
          ? "broken"
          : turnedAway
            ? "no-access"
            : elsewhere
              ? "redirected"
              : "rendered";
      let screenshot: string | undefined;
      if (outcome !== "no-access") {
        screenshot = `crawl/${persona.key}/${entry.route.replace(/[/[\]]+/g, "_").replace(/^_/, "") || "root"}.jpg`;
        await page
          .screenshot({ path: path.join(__dirname, "..", "out", screenshot), type: "jpeg", quality: 55 })
          .catch(() => undefined);
      }
      rows.push({
        route: entry.route,
        url: entry.url,
        status,
        outcome,
        landed: final.pathname + final.search,
        ms: Date.now() - started,
        heading: (await page.locator("h1").first().innerText({ timeout: 1000 }).catch(() => "")).slice(0, 120),
        navError,
        relogin,
        screenshot,
        ...bucket,
      });
    }
    writeOut(`crawl/${persona.key}.json`, { persona: persona.key, pages: rows, blocked: [...new Set(blocked)] });
    await context.close();
    const failed = rows.filter((r) => "calls" in r && r.calls.some((c) => c.status >= 500));
    expect.soft(failed.map((r) => r.route), "pages whose API calls answered 5xx").toEqual([]);
  });
}
