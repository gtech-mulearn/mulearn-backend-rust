// Shared pieces of the write-flow tests (tests/flows/): a Flow drives one or more browser contexts, times each
// step with the API calls it made, keeps database checks and screenshots, and writes out/flows/<flow>.json.
// sql() reads the browser run's throwaway database (mu_test_e2e_ui) and nothing else; codeMailedTo() reads the
// SMTP sink the worker mails into.
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import type { Browser, BrowserContext, Page, Response } from "@playwright/test";
import { API } from "../playwright.config";
import { type Bucket, type Call, emptyBucket, isolate, record } from "./record";
import { OUT_DIR, statePath, writeOut } from "./personas";

const DEVCLONE = path.resolve(__dirname, "..", "..", "..", "_worktrees", ".tools", "devclone.sh");
export const DB = "mu_test_e2e_ui";
export const MAILS = process.env.E2E_MAILS ?? "/mnt/storage/mulearn-rs/e2e/run/mails";

// ─── Database ────────────────────────────────────────────────────────────────

/** Rows of a read on mu_test_e2e_ui, tab-split (NULL comes back as the text "NULL"). The client defaults to
 * latin1, so the connection is switched to utf8mb4 first or a non-ASCII literal matches nothing. */
export function sql(query: string): string[][] {
  const out = execFileSync("bash", [DEVCLONE, "sql", DB, "-N", "-e", `SET NAMES utf8mb4; ${query}`], {
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"],
    timeout: 60_000,
  });
  return out
    .split("\n")
    .filter((l) => l.length > 0)
    .map((l) => l.split("\t"));
}

export const sqlOne = (query: string): string | undefined => sql(query)[0]?.[0];

/** A MySQL string literal. */
export const lit = (s: string): string => `'${s.replace(/\\/g, "\\\\").replace(/'/g, "\\'")}'`;

// ─── Mail ────────────────────────────────────────────────────────────────────

const READ_MAIL = `
import email, email.policy, pathlib, sys
folder, want, after = pathlib.Path(sys.argv[1]), sys.argv[2].strip().lower(), float(sys.argv[3])
for p in sorted(folder.glob("*.eml"), key=lambda p: int(p.stem), reverse=True):
    if p.stat().st_mtime < after:
        continue
    m = email.message_from_bytes(p.read_bytes(), policy=email.policy.default)
    if want in [r.strip().lower() for r in str(m.get("X-Envelope-To", "")).split(",")]:
        body = m.get_body(preferencelist=("plain", "html"))
        print(p.name)
        print(m.get("Subject", ""))
        print(body.get_content() if body else "")
        break
`;

export type Mail = { file: string; subject: string; body: string };

/** The newest mail to `address` written after `afterMs`, waiting for it up to `timeoutMs`. */
export async function mailTo(address: string, afterMs: number, timeoutMs = 45_000): Promise<Mail | undefined> {
  const until = Date.now() + timeoutMs;
  while (Date.now() < until) {
    const out = execFileSync("python3", ["-I", "-c", READ_MAIL, MAILS, address, String(afterMs / 1000 - 1)], {
      encoding: "utf8",
    });
    if (out.trim()) {
      const [file, subject, ...rest] = out.split("\n");
      return { file, subject, body: rest.join("\n") };
    }
    await new Promise((r) => setTimeout(r, 1000));
  }
  return undefined;
}

/** The six-digit code in a mail (subject first, then body). */
export function codeIn(mail: Mail): string | undefined {
  return (mail.subject.match(/\b(\d{6})\b/) ?? mail.body.match(/\b(\d{6})\b/))?.[1];
}

// ─── UI helpers ──────────────────────────────────────────────────────────────

/** The text of the first sonner toast matching `re` (waits for it). */
export async function toast(page: Page, re: RegExp, timeout = 15_000): Promise<string> {
  const t = page.locator("[data-sonner-toast]").filter({ hasText: re }).first();
  await t.waitFor({ timeout });
  return (await t.innerText()).replace(/\s+/g, " ").trim();
}

/** Texts of every toast on screen now. */
export async function toasts(page: Page): Promise<string[]> {
  return (await page.locator("[data-sonner-toast]").allInnerTexts()).map((s) => s.replace(/\s+/g, " ").trim());
}

/** Waits for the API response whose method and path match, returns its status and JSON body. */
export async function apiCall(
  page: Page,
  method: string,
  pathRe: RegExp,
  action: () => Promise<unknown>,
  timeout = 30_000,
): Promise<{ status: number; body: unknown; res: Response }> {
  const wait = page.waitForResponse(
    (r) => r.url().startsWith(API) && r.request().method() === method && pathRe.test(new URL(r.url()).pathname),
    { timeout },
  );
  await action();
  const res = await wait;
  const body = await res.json().catch(() => undefined);
  return { status: res.status(), body, res };
}

/** Logs in through the dashboard's form (a fresh session, never a saved state). */
export async function loginForm(page: Page, identifier: string, password: string): Promise<string> {
  await page.goto("/login");
  await page.locator('input[name="emailOrMuid"]').fill(identifier);
  await page.locator('input[name="password"]').fill(password);
  await page.getByRole("button", { name: "Sign in" }).click();
  await page.waitForURL((u) => !u.pathname.startsWith("/login"), { timeout: 30_000 });
  return new URL(page.url()).pathname;
}

/** The onboarding a learner with no interests gets (same steps as global-setup.ts's completeOnboarding). */
export async function completeOnboarding(page: Page): Promise<void> {
  await page.getByRole("button", { name: "I know what I want" }).click();
  const arrow = page.locator("button.w-14.h-14.rounded-full");
  for (const heading of [/which one feels/i, /long-\s*term tech goal/i]) {
    await page.getByRole("heading", { name: heading }).waitFor();
    await page.getByRole("button").filter({ hasText: /\w{3,}/ }).first().click();
    await arrow.click();
  }
  await page.waitForURL((u) => !u.pathname.startsWith("/onboarding"), { timeout: 30_000 });
}

export const settle = (page: Page, ms = 15_000) =>
  page.waitForLoadState("networkidle", { timeout: ms }).catch(() => undefined);

// ─── The flow record ─────────────────────────────────────────────────────────

export type FailedCall = { method: string; path: string; status: number; message?: string; requestId?: string };
export type Step = Bucket & { step: string; ok: boolean; ms: number; note?: string; failedCalls?: FailedCall[] };
export type DbCheck = { what: string; expected: unknown; got: unknown; ok: boolean };

const slug = (s: string) =>
  s
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-|-$/g, "")
    .slice(0, 60);

function messageOf(body: unknown): string | undefined {
  if (!body || typeof body !== "object") return undefined;
  const b = body as Record<string, unknown>;
  const m = b.message ?? b.detail ?? b.error ?? b;
  return (typeof m === "string" ? m : JSON.stringify(m)).slice(0, 400);
}

export class Flow {
  readonly steps: Step[] = [];
  readonly dbChecks: DbCheck[] = [];
  readonly screenshots: string[] = [];
  readonly notes: string[] = [];
  /** A unique tag for anything the flow creates. */
  readonly stamp = `e2e-flow-${Date.now()}`;
  private bucket: Bucket = emptyBucket();
  private failed: FailedCall[] = [];
  private pending: Promise<unknown>[] = [];
  private contexts: BrowserContext[] = [];
  private offered = true;

  constructor(
    readonly name: string,
    readonly personas: string[],
  ) {
    fs.rmSync(path.join(OUT_DIR, "flows", name), { recursive: true, force: true });
  }

  /** A new isolated context, logged in as `persona` from its saved state (or logged out), recorded. */
  async open(browser: Browser, persona?: string): Promise<Page> {
    const context = await browser.newContext(persona ? { storageState: statePath(persona) } : {});
    await isolate(context);
    this.contexts.push(context);
    const page = await context.newPage();
    this.watch(page);
    return page;
  }

  watch(page: Page): void {
    record(page, () => this.bucket);
    page.on("response", (res) => {
      if (!res.url().startsWith(API) || res.status() < 400 || res.request().method() === "OPTIONS") return;
      const failed = this.failed;
      this.pending.push(
        res
          .json()
          .catch(() => undefined)
          .then((body) =>
            failed.push({
              method: res.request().method(),
              path: new URL(res.url()).pathname,
              status: res.status(),
              message: messageOf(body),
              requestId: res.headers()["x-request-id"],
            }),
          ),
      );
    });
  }

  /** Runs one step; a thrown error fails it (with a screenshot of `page`). Returns whether it passed. */
  async step(name: string, page: Page | undefined, fn: () => Promise<string | void>): Promise<boolean> {
    this.bucket = emptyBucket();
    this.failed = [];
    this.pending = [];
    const started = Date.now();
    let ok = true;
    let note: string | undefined;
    try {
      note = (await fn()) || undefined;
    } catch (err) {
      ok = false;
      note = (err instanceof Error ? err.message : String(err)).split("\n").slice(0, 4).join(" ").slice(0, 700);
    }
    const ms = Date.now() - started;
    await Promise.race([Promise.all(this.pending), new Promise((r) => setTimeout(r, 1500))]);
    if (!ok && page) await this.shot(page, `fail-${slug(name)}`);
    const failedCalls = this.failed.length ? [...this.failed] : undefined;
    this.steps.push({ step: name, ok, ms, ...this.bucket, note, failedCalls });
    return ok;
  }

  /** The API calls the running step has made so far. */
  currentCalls(): Call[] {
    return [...this.bucket.calls];
  }

  /** Records a step that was not run because an earlier one failed. */
  skip(name: string, why = "not run: an earlier step failed"): void {
    this.steps.push({ step: name, ok: false, ms: 0, ...emptyBucket(), note: why });
  }

  check(what: string, expected: unknown, got: unknown, ok = String(expected) === String(got)): boolean {
    this.dbChecks.push({ what, expected, got, ok });
    return ok;
  }

  notOffered(note: string): void {
    this.offered = false;
    this.notes.push(note);
  }

  note(text: string): void {
    this.notes.push(text);
  }

  async shot(page: Page, label: string): Promise<void> {
    const rel = `flows/${this.name}/${slug(label)}.png`;
    await page
      .screenshot({ path: path.join(OUT_DIR, rel), fullPage: false })
      .then(() => this.screenshots.push(rel))
      .catch(() => undefined);
  }

  get ok(): boolean | null {
    if (!this.offered && this.steps.every((s) => s.ok) && this.dbChecks.length === 0) return null;
    return this.steps.every((s) => s.ok) && this.dbChecks.every((c) => c.ok);
  }

  async finish(): Promise<boolean | null> {
    for (const c of this.contexts) await c.close().catch(() => undefined);
    writeOut(`flows/${this.name}.json`, {
      flow: this.name,
      personas: this.personas,
      ok: this.ok,
      notes: this.notes,
      steps: this.steps,
      dbChecks: this.dbChecks,
      screenshots: this.screenshots,
    });
    return this.ok;
  }
}

/** Median and slowest API call time over a list of flow results (for the report). */
export function callStats(steps: Step[]): { calls: number; medianMs: number; maxMs: number } {
  const ms = steps.flatMap((s) => s.calls.map((c: Call) => c.ms)).filter((n) => n >= 0).sort((a, b) => a - b);
  return { calls: ms.length, medianMs: ms[Math.floor(ms.length / 2)] ?? 0, maxMs: ms[ms.length - 1] ?? 0 };
}
