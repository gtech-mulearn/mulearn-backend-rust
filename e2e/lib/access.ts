// Shared pieces of the access-control browser tests (tests/access/): the editor's routes, direct API calls made
// with a persona's own session (the dashboard's route guard still reads role titles, so a non-Admin's access is
// checked through the API with their token), and the dialogs every screen may open first.
import type { Browser, BrowserContext, Locator, Page } from "@playwright/test";
import { API } from "../playwright.config";
import { type Flow, lit, settle, sql, sqlOne } from "./flows";
import { personas } from "./personas";

export const A = "/api/v1/dashboard/access";
export const ME = "/api/v1/me/access";
export const UI = "/dashboard/management/access";

export type Answer = { status: number; body: Record<string, unknown> | undefined };

/** The general message of an envelope, or its first field message. */
export function general(body: Answer["body"]): string | undefined {
  const m = body?.message as Record<string, unknown> | undefined;
  const g = m?.general;
  if (Array.isArray(g) && g.length) return typeof g[0] === "string" ? g[0] : JSON.stringify(g[0]);
  return undefined;
}

/** The persona's current access token, after a page load lets the dashboard refresh it. */
async function token(context: BrowserContext): Promise<string> {
  const c = (await context.cookies()).find((k) => k.name === "accessToken");
  if (!c) throw new Error("no accessToken cookie: the persona is not logged in");
  return c.value;
}

/** Calls mulearn-api (through the gateway) as the page's persona. */
export async function api(page: Page, method: string, path: string, body?: unknown): Promise<Answer> {
  const res = await page.request.fetch(`${API}${path}`, {
    method,
    headers: { Authorization: `Bearer ${await token(page.context())}`, "Content-Type": "application/json" },
    data: body === undefined ? undefined : JSON.stringify(body),
    failOnStatusCode: false,
  });
  const json = (await res.json().catch(() => undefined)) as Answer["body"];
  return { status: res.status(), body: json };
}

/** Waits until `locator` and everything in it stop animating (a sheet sliding in), so a screenshot shows it whole. */
export async function still(locator: Locator): Promise<void> {
  await locator.evaluate((el) => Promise.all(el.getAnimations({ subtree: true }).map((a) => a.finished)));
}

/** A page logged in as `persona`, with the "what's new" dialog and the tour dismissed whenever they show. */
export async function open(flow: Flow, browser: Browser, persona: string): Promise<Page> {
  const page = await flow.open(browser, persona);
  await page.addLocatorHandler(page.getByRole("dialog", { name: /what's new/i }), async () => {
    await page.getByRole("button", { name: "Got it" }).click();
  });
  await page.addLocatorHandler(page.getByRole("button", { name: "Skip tour" }), async () => {
    await page.getByRole("button", { name: "Skip tour" }).click();
  });
  await page.goto("/dashboard");
  await settle(page, 10_000);
  return page;
}

/** Opens an editor page and waits for its heading and for /me/access (edit controls wait for it). */
export async function visit(page: Page, path: string, heading: string | RegExp): Promise<void> {
  const me = page.waitForResponse((r) => new URL(r.url()).pathname === ME, { timeout: 30_000 }).catch(() => undefined);
  await page.goto(`${UI}${path}`);
  await page.getByRole("heading", { level: 1, name: heading }).waitFor({ timeout: 30_000 });
  await me;
  await settle(page, 8_000);
}

/** The account of a persona: id, muid, full name. */
export function account(key: string): { id: string; muid: string; name: string } {
  const p = personas().find((x) => x.key === key && !x.missing);
  if (!p?.muid) throw new Error(`no persona ${key}`);
  const row = sql(`SELECT id, muid, full_name FROM user WHERE muid = ${lit(p.muid)}`)[0];
  if (!row) throw new Error(`no account for persona ${key}`);
  return { id: row[0], muid: row[1], name: row[2] };
}

/** The admin persona's account (the dev clone's admin). */
export const admin = () => account("admin");

/** Picks a person in a PersonPicker inside `scope` by muid. */
export async function pickPerson(page: Page, scope: Locator, muid: string, name: string): Promise<void> {
  await scope.getByRole("button", { name: /Search by name or muid/ }).click();
  const input = page.getByPlaceholder("Type to search…");
  await input.fill(muid);
  const option = page.getByRole("option").filter({ hasText: name }).first();
  await option.waitFor({ timeout: 20_000 });
  await option.click();
}

/** Chooses `option` in the Radix select whose aria-label is `label`, inside `scope`. */
export async function choose(page: Page, scope: Locator, label: string, option: string | RegExp): Promise<void> {
  await scope.getByRole("combobox", { name: label }).click();
  await page.getByRole("option", { name: option }).first().click();
}

/** The newest access_audit row of `action` (and role or user when given): id, actor, reason, undoes. */
export function lastAudit(action: string, where = ""): string[] | undefined {
  return sql(
    `SELECT id, IFNULL(actor_id,'NULL'), IFNULL(reason,'NULL'), IFNULL(undoes,'NULL') FROM access_audit
     WHERE action = ${lit(action)} ${where} ORDER BY created_at DESC, id DESC LIMIT 1`,
  )[0];
}

/** How many access_audit rows match. */
export const auditCount = (where: string) => Number(sqlOne(`SELECT COUNT(*) FROM access_audit WHERE ${where}`) ?? 0);

/** A role made through the API by the admin page, granting `grants`; its id. */
export async function makeRole(
  page: Page,
  title: string,
  scope: string,
  grants: { permission: string; scope_rule: string }[],
): Promise<string> {
  const made = await api(page, "POST", `${A}/roles/`, { title, scope_kind: scope });
  if (made.status !== 200) throw new Error(`role not made: ${made.status} ${general(made.body)}`);
  const id = ((made.body?.response as Record<string, unknown>).role as Record<string, string>).id;
  if (grants.length) {
    const saved = await api(page, "PUT", `${A}/roles/${id}/grants/`, { grants });
    if (saved.status !== 200) throw new Error(`grants not saved: ${saved.status} ${general(saved.body)}`);
  }
  return id;
}

/** `id` with its first digit full-width: the database's collation folds it back to the same row (ACC-3). */
export function lookAlike(id: string): string {
  return id.replace(/[0-9]/, (d) => String.fromCharCode(0xff10 + Number(d)));
}

/** Polls `probe` until it returns true or `ms` pass; how long it took, or undefined. */
export async function until(probe: () => Promise<boolean>, ms: number, every = 2_000): Promise<number | undefined> {
  const started = Date.now();
  while (Date.now() - started < ms) {
    if (await probe()) return Date.now() - started;
    await new Promise((r) => setTimeout(r, every));
  }
  return undefined;
}

/** Throws unless `got` equals `want`. */
export function expectEq(what: string, want: unknown, got: unknown): void {
  if (JSON.stringify(want) !== JSON.stringify(got)) {
    throw new Error(`${what}: expected ${JSON.stringify(want)}, got ${JSON.stringify(got)}`);
  }
}
