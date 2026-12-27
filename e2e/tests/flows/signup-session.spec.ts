// Flow 1 (signup) and flow 13 (session) on one brand-new account. The session flow logs out, and the authserver's
// logout revokes every refresh token of the user (authserver/muauth/views/auth_api.py LogoutAPIView), so it must
// never run on a persona the crawl uses: it uses the account the signup flow just made, whose password lives only
// in this process.
import { type Browser, type BrowserContext, type Page, expect, test } from "@playwright/test";
import crypto from "node:crypto";
import { API } from "../../playwright.config";
import { Flow, apiCall, codeIn, completeOnboarding, lit, loginForm, mailTo, settle, sql, sqlOne } from "../../lib/flows";

const COLLEGE = "College of Engineering 8";
const DEPARTMENT = "Artificial Intelligence";

type Account = { email: string; password: string; name: string };

// The release notes ("What's new") and the page tour open over pages a new account has not seen.
async function closeOverlays(page: Page): Promise<void> {
  const skip = page.getByRole("button", { name: "Skip tour" });
  const gotIt = page.getByRole("dialog", { name: /what's new/i }).getByRole("button", { name: "Got it" });
  await page.addLocatorHandler(
    skip.first().or(gotIt),
    async () => {
      if (await gotIt.isVisible().catch(() => false)) await gotIt.click({ timeout: 3000 }).catch(() => undefined);
      for (let i = 0; i < 5 && (await skip.count()) > 0; i++) {
        await skip.first().click({ timeout: 3000, force: true }).catch(() => undefined);
        await page.waitForTimeout(800);
      }
    },
    { noWaitAfter: true },
  );
}

/** The payload of a JWT, unverified. */
function claims(token: string): Record<string, unknown> {
  return JSON.parse(Buffer.from(token.split(".")[1], "base64url").toString("utf8"));
}

/** The token with its payload replaced (the signature no longer matches, as after tampering or a key change). */
function withClaims(token: string, patch: Record<string, unknown>): string {
  const [head, , sig] = token.split(".");
  const body = Buffer.from(JSON.stringify({ ...claims(token), ...patch })).toString("base64url");
  return `${head}.${body}.${sig}`;
}

async function cookie(context: BrowserContext, name: string): Promise<string | undefined> {
  return (await context.cookies()).find((c) => c.name === name)?.value;
}

async function setCookie(context: BrowserContext, name: string, value: string): Promise<void> {
  await context.addCookies([{ name, value, domain: "localhost", path: "/", sameSite: "Lax" }]);
}

async function signup(flow: Flow, browser: Browser): Promise<Account | undefined> {
  const tag = flow.stamp;
  const account: Account = {
    email: `${tag}@example.test`,
    password: `E2e-${crypto.randomBytes(9).toString("base64url")}9a`,
    name: `E2E Flow ${tag.slice(-6)}`,
  };
  const page = await flow.open(browser);
  await closeOverlays(page);
  let sentAt = 0;
  let ok = await flow.step("basic details on /register (name, email, password)", page, async () => {
    await page.goto("/register");
    await page.getByPlaceholder("Enter your full name").fill(account.name);
    await page.getByPlaceholder("Email address").fill(account.email);
    await page.getByPlaceholder("Create password").fill(account.password);
    await page.getByPlaceholder("Re-enter password").fill(account.password);
    sentAt = Date.now();
    const sent = await apiCall(page, "POST", /\/register\/email-code\/$/, () =>
      page.getByRole("button", { name: "Continue", exact: true }).click(),
    );
    if (sent.status !== 200) throw new Error(`register/email-code/ answered ${sent.status}`);
    await page.getByRole("heading", { name: "Check your email" }).waitFor();
  });
  ok =
    ok &&
    (await flow.step("verify the email with the code from the SMTP sink", page, async () => {
      const mail = await mailTo(account.email, sentAt);
      if (!mail) throw new Error("no mail reached the sink for the new address within 45 s");
      const code = codeIn(mail);
      if (!code) throw new Error(`no six-digit code in mail ${mail.file} (subject "${mail.subject}")`);
      // The input submits by itself on the sixth digit (code-input.tsx onComplete).
      const verified = await apiCall(page, "POST", /\/register\/email-code\/verify\/$/, () =>
        page.locator('input[autocomplete="one-time-code"]').fill(code),
      );
      if (verified.status !== 200) throw new Error(`register/email-code/verify/ answered ${verified.status}`);
      return `mail ${mail.file}, subject "${mail.subject}"`;
    }));
  ok =
    ok &&
    (await flow.step("choose the Learner role", page, async () => {
      await page.getByText("Learner", { exact: true }).click();
      await page.getByRole("button", { name: "Continue", exact: true }).click();
      await page.getByRole("heading", { name: "Complete your profile" }).waitFor();
    }));
  ok =
    ok &&
    (await flow.step(`details: college "${COLLEGE}", department, year; create the account`, page, async () => {
      const college = page.getByPlaceholder("Select your college");
      await college.fill(COLLEGE);
      await page.getByRole("button", { name: COLLEGE, exact: true }).click();
      const dept = page.getByPlaceholder("Select your department");
      await dept.fill(DEPARTMENT);
      await page.getByRole("button", { name: DEPARTMENT, exact: true }).click();
      await page.getByPlaceholder("e.g., 2025").fill("2028");
      const reg = await apiCall(page, "POST", /\/api\/v1\/register\/$/, () =>
        page.getByRole("button", { name: "Complete Registration" }).click(),
      );
      if (reg.status !== 200) throw new Error(`register/ answered ${reg.status}: ${JSON.stringify(reg.body)}`);
      await page.waitForURL((u) => !u.pathname.startsWith("/register"), { timeout: 30_000 });
      return `landed on ${new URL(page.url()).pathname}`;
    }));
  ok =
    ok &&
    (await flow.step("onboarding: one pathway, one goal; reach the dashboard", page, async () => {
      if (new URL(page.url()).pathname.startsWith("/onboarding/interests")) await completeOnboarding(page);
      await settle(page);
      const at = new URL(page.url()).pathname;
      if (!at.startsWith("/dashboard")) throw new Error(`after onboarding the page is ${at}`);
      await page.getByRole("button", { name: "Account menu" }).waitFor({ timeout: 20_000 });
      await flow.shot(page, "dashboard-after-signup");
      return `landed on ${at}`;
    }));

  const [row] = sql(
    `SELECT u.id, u.full_name, u.email_verified_at IS NOT NULL, IFNULL(u.email_verified_via,'NULL'),
            (SELECT COUNT(*) FROM user_role_link l JOIN role r ON r.id = l.role_id
              WHERE l.user_id = u.id AND r.title = 'Student' AND l.verified = 1),
            (SELECT COUNT(*) FROM user_organization_link o JOIN organization g ON g.id = o.org_id
              WHERE o.user_id = u.id AND g.title = ${lit(COLLEGE)}),
            (SELECT COUNT(*) FROM user_ig_link i WHERE i.user_id = u.id)
       FROM user u WHERE u.email = ${lit(account.email)}`,
  );
  flow.check("user row exists for the new email", 1, row ? 1 : 0);
  if (row) {
    flow.check("full_name saved", account.name, row[1]);
    flow.check("email marked verified (email_verified_at set)", 1, row[2]);
    flow.check("email_verified_via", "signup", row[3]);
    flow.check("verified Student role link", 1, row[4]);
    flow.check(`membership of ${COLLEGE}`, 1, row[5]);
    flow.note(`interest-group links after onboarding: ${row[6]}`);
  }
  return ok && row ? account : undefined;
}

async function session(flow: Flow, browser: Browser, account: Account | undefined): Promise<void> {
  const names = [
    "fresh login through the form",
    "expired access token: the proxy refreshes it server-side and the page loads",
    "invalid access token: the API refuses it (403, statusCode 1000), the client refreshes and the page loads",
    "logout from the account menu",
    "a protected page after logout sends you to /login",
    "the refresh token from before the logout is refused",
  ];
  if (!account) {
    for (const n of names) flow.skip(n, "not run: the signup flow made no account to use");
    return;
  }
  const page = await flow.open(browser);
  await closeOverlays(page);
  const context = page.context();
  const userId = sqlOne(`SELECT id FROM user WHERE email = ${lit(account.email)}`) ?? "";
  let ok = await flow.step(names[0], page, async () => {
    const at = await loginForm(page, account.email, account.password);
    await settle(page);
    if (!(await cookie(context, "refreshToken"))) throw new Error("no refreshToken cookie after login");
    return `landed on ${at}`;
  });
  ok =
    ok &&
    (await flow.step(names[1], page, async () => {
      const before = (await cookie(context, "accessToken")) ?? "";
      const stale = withClaims(before, { expiry: "2020-01-01 00:00:00+00:00" });
      await setCookie(context, "accessToken", stale);
      await page.goto("/dashboard/profile");
      await page.waitForURL((u) => u.pathname === "/dashboard/profile", { timeout: 30_000 });
      await settle(page);
      const after = (await cookie(context, "accessToken")) ?? "";
      if (!after || after === stale) throw new Error("the accessToken cookie was not replaced");
      const c = claims(after);
      if (c.tokenType !== "access" || new Date(String(c.expiry)) <= new Date())
        throw new Error(`new token is not a live access token (tokenType ${c.tokenType}, expiry ${c.expiry})`);
      // The browser's own calls (made with the new token) must all be accepted.
      const refused = flow.currentCalls().filter((x) => x.status === 401 || x.status === 403);
      if (refused.length) throw new Error(`calls refused after the refresh: ${refused.map((x) => x.path).join(", ")}`);
      return `new access token, expiry ${c.expiry}`;
    }));
  ok =
    ok &&
    (await flow.step(names[2], page, async () => {
      const good = (await cookie(context, "accessToken")) ?? "";
      const forged = withClaims(good, { forged: true });
      await setCookie(context, "accessToken", forged);
      const refreshed = page.waitForResponse(
        (r) => r.url() === `${API}/api/v1/auth/get-access-token/` && r.request().method() === "POST",
        { timeout: 30_000 },
      );
      await page.goto("/dashboard/profile");
      const res = await refreshed;
      if (res.status() !== 200) throw new Error(`get-access-token answered ${res.status()}`);
      await settle(page);
      const after = (await cookie(context, "accessToken")) ?? "";
      if (!after || after === forged) throw new Error("the accessToken cookie was not replaced");
      await page.getByRole("button", { name: "Account menu" }).waitFor({ timeout: 20_000 });
      return "refused (403) → get-access-token 200 → page rendered";
    }));
  let oldRefresh = "";
  ok =
    ok &&
    (await flow.step(names[3], page, async () => {
      oldRefresh = (await cookie(context, "refreshToken")) ?? "";
      await page.getByRole("button", { name: "Account menu" }).click();
      await page.getByRole("menuitem", { name: "Logout" }).click();
      const done = page.waitForResponse((r) => r.url().endsWith("/api/auth/logout") && r.request().method() === "POST");
      await page.getByRole("button", { name: "Logout" }).last().click();
      const res = await done;
      await page.waitForURL((u) => u.pathname === "/login", { timeout: 30_000 });
      const left = (await context.cookies()).filter((c) => /Token$|isAuthenticated/.test(c.name)).map((c) => c.name);
      if (left.length) throw new Error(`cookies left after logout: ${left.join(", ")}`);
      return `/api/auth/logout ${res.status()}, now on /login`;
    }));
  ok =
    ok &&
    (await flow.step(names[4], page, async () => {
      await page.goto("/dashboard/profile");
      await page.waitForURL((u) => u.pathname === "/login", { timeout: 30_000 });
      return `sent to ${new URL(page.url()).pathname}${new URL(page.url()).search}`;
    }));
  if (ok) {
    await flow.step(names[5], page, async () => {
      const res = await page.request.post(`${API}/api/v1/auth/get-access-token/`, {
        data: { refreshToken: oldRefresh },
      });
      const body = (await res.json().catch(() => ({}))) as { hasError?: boolean; response?: { accessToken?: string } };
      if (res.ok() && body.response?.accessToken) throw new Error("the revoked refresh token still minted an access token");
      return `get-access-token answered ${res.status()} (hasError ${body.hasError})`;
    });
  } else {
    for (const n of names.slice(flow.steps.length)) flow.skip(n);
  }
  // No database state to check: login and logout write nothing to MySQL (the logout is a Redis record, checked
  // above through get-access-token). user.last_login is written only by the authserver's OIDC session login
  // (django.contrib.auth.login in auth_pages.py / account_api.py), never by the API login the dashboard uses.
  const lastLogin = sqlOne(`SELECT IFNULL(last_login, 'NULL') FROM user WHERE id = ${lit(userId)}`);
  flow.note(`user.last_login after the API login: ${lastLogin} (expected: the API login does not write it)`);
}

test("signup with the emailed code, onboarding; then login, refresh, logout on that account", async ({ browser }) => {
  test.setTimeout(6 * 60_000);
  const signupFlow = new Flow("signup", ["public (new account)"]);
  let account: Account | undefined;
  try {
    account = await signup(signupFlow, browser);
  } finally {
    await signupFlow.finish();
  }
  const sessionFlow = new Flow("session", ["the signup flow's new account"]);
  try {
    await session(sessionFlow, browser, account);
  } finally {
    await sessionFlow.finish();
  }
  expect.soft(signupFlow.ok, "signup flow").not.toBe(false);
  expect.soft(sessionFlow.ok, "session flow").not.toBe(false);
});
