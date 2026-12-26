// Records what a page does on the network and in its console while a test drives it: every call to the API
// gateway (method, path, status, time, which upstream served it), failed requests, console errors and page errors.
import type { BrowserContext, Page, Request } from "@playwright/test";
import { API } from "../playwright.config";

// The gateway sends these to the authserver (tools/e2e_gateway.py AUTH_ROUTES); everything else to mulearn-api.
const AUTH_ROUTES =
  /^\/api\/v1\/auth\/(request-otp|get-access-token|logout|token-verification|signin-with-google|google\/|signin-with-apple|apple\/)/;

export type Call = {
  method: string;
  path: string;
  query: string;
  status: number;
  ms: number;
  upstream: "rust" | "authserver";
  error?: string;
  requestId?: string;
};

export type Bucket = { calls: Call[]; consoleErrors: string[]; pageErrors: string[] };

export const emptyBucket = (): Bucket => ({ calls: [], consoleErrors: [], pageErrors: [] });

function callOf(req: Request, status: number, error?: string, requestId?: string): Call | null {
  if (!req.url().startsWith(API)) return null;
  const url = new URL(req.url());
  const timing = req.timing();
  return {
    method: req.method(),
    path: url.pathname,
    query: url.search,
    status,
    ms: timing.responseEnd >= 0 ? Math.round(timing.responseEnd * 10) / 10 : -1,
    upstream: AUTH_ROUTES.test(url.pathname) ? "authserver" : "rust",
    ...(error ? { error } : {}),
    ...(requestId ? { requestId } : {}),
  };
}

// Token refreshes in flight, per page. A navigation that cancels one loses the session: the authserver has
// already spent the old refresh token, and the browser never stores the new one. The crawl waits for them.
const REFRESH = /\/api\/v1\/auth\/(get-access-token|refresh-token)\//;
const inFlight = new WeakMap<Page, number>();

export async function settle(page: Page, timeoutMs = 15_000): Promise<void> {
  const until = Date.now() + timeoutMs;
  while ((inFlight.get(page) ?? 0) > 0 && Date.now() < until) await page.waitForTimeout(100);
}

// Attaches the listeners once; `current()` names the bucket that collects at each moment, so a test can move
// from page to page without re-attaching.
export function record(page: Page, current: () => Bucket): void {
  const track = (req: Request, step: number) => {
    if (REFRESH.test(req.url())) inFlight.set(page, Math.max(0, (inFlight.get(page) ?? 0) + step));
  };
  page.on("request", (req) => track(req, 1));
  page.on("requestfinished", (req) => track(req, -1));
  page.on("requestfailed", (req) => track(req, -1));
  page.on("requestfinished", async (req) => {
    const res = await req.response().catch(() => null);
    const call = callOf(req, res?.status() ?? 0, undefined, res?.headers()["x-request-id"]);
    if (call && req.method() !== "OPTIONS") current().calls.push(call);
  });
  page.on("requestfailed", (req) => {
    const call = callOf(req, 0, req.failure()?.errorText ?? "failed");
    if (call && req.method() !== "OPTIONS") current().calls.push(call);
  });
  page.on("console", (msg) => {
    if (msg.type() === "error") current().consoleErrors.push(msg.text().slice(0, 500));
  });
  page.on("pageerror", (err) => current().pageErrors.push(String(err.message).slice(0, 500)));
}

// Nothing leaves the machine: a request to any host but this one (fonts, analytics, a real backend named in a
// stale setting) is aborted and counted, so the report can show what the dashboard tried to reach.
export const blocked: string[] = [];
export async function isolate(context: BrowserContext): Promise<void> {
  await context.route("**/*", (route) => {
    const url = new URL(route.request().url());
    if (["localhost", "127.0.0.1", "[::1]"].includes(url.hostname) || url.protocol === "data:" || url.protocol === "blob:") {
      return route.continue();
    }
    blocked.push(url.origin);
    return route.abort("blockedbyclient");
  });
}
