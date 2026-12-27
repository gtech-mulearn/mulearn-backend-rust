// Flow 12: the admin approves a pending role request on the unified Role Verification page (Enabler tab: the
// generic user-role queue). The request is the newest unverified Enabler link of an active account already in
// the database. Database: the link is verified afterwards.
import { type Browser, type Page, expect, test } from "@playwright/test";
import { Flow, apiCall, lit, settle, sql, sqlOne, toast } from "../../lib/flows";

// sql() talks latin1 by default; muids and names may hold other characters.
const q = (query: string) => sql(`SET NAMES utf8mb4; ${query}`);
const one = (query: string) => sqlOne(`SET NAMES utf8mb4; ${query}`);

async function open(flow: Flow, browser: Browser, persona: string): Promise<Page> {
  const page = await flow.open(browser, persona);
  await page.addLocatorHandler(page.getByRole("dialog", { name: /what's new/i }), async () => {
    await page.getByRole("button", { name: "Got it" }).click();
  });
  await page.addLocatorHandler(page.getByRole("button", { name: "Skip tour" }), async () => {
    await page.getByRole("button", { name: "Skip tour" }).click();
  });
  return page;
}

test("admin approves a pending Enabler role request", async ({ browser }) => {
  const flow = new Flow("role-verification", ["admin"]);
  const pending = q(
    `SELECT ur.id, u.muid, u.full_name FROM user_role_link ur JOIN role r ON r.id = ur.role_id JOIN user u ON u.id = ur.user_id
     WHERE ur.verified = 0 AND r.title = 'Enabler' AND u.deleted_at IS NULL AND u.suspended_at IS NULL
     ORDER BY ur.created_at DESC LIMIT 1`,
  )[0];
  try {
    if (!pending) {
      flow.notOffered("no pending Enabler request in mu_test_e2e_ui, and no persona can file one through the UI");
      return;
    }
    const [linkId, muid, fullName] = pending;
    flow.note(`request ${linkId}`);
    const ad = await open(flow, browser, "admin");

    const listed = await flow.step("admin opens the Enabler queue and finds the request", ad, async () => {
      await ad.goto("/dashboard/management/role-verification?tab=enabler");
      await settle(ad);
      // Wait for the search's own answer: a later refetch re-renders the rows and closes an open dialog.
      await apiCall(ad, "GET", /\/dashboard\/user\/verification\/$/, () =>
        ad.getByPlaceholder(/Search name, email, MuID/).fill(muid),
      );
      await settle(ad, 5000);
      await ad.getByRole("row").filter({ hasText: fullName }).first().waitFor({ timeout: 20_000 });
      await flow.shot(ad, "enabler-queue");
    });

    const done =
      listed &&
      (await flow.step("admin approves it and confirms", ad, async () => {
        const row = ad.getByRole("row").filter({ hasText: fullName }).first();
        await row.getByRole("button", { name: "Approve" }).click();
        const confirm = ad
          .locator('[role="alertdialog"], [role="dialog"]')
          .filter({ hasText: "Approve Role Request" });
        await confirm.waitFor({ timeout: 10_000 });
        const r = await apiCall(ad, "PATCH", new RegExp(`/dashboard/user/verification/${linkId}/$`), () =>
          confirm.getByRole("button", { name: "Approve" }).click(),
        );
        if (r.status >= 400) throw new Error(`verify answered ${r.status}: ${JSON.stringify(r.body).slice(0, 300)}`);
        const note = (await toast(ad, /./, 5000).catch(() => "")) || undefined;
        await settle(ad);
        await flow.shot(ad, "approved");
        return note;
      }));
    if (!listed) flow.skip("admin approves it and confirms");

    if (done) {
      flow.check("role link verified", "1", one(`SELECT verified FROM user_role_link WHERE id = ${lit(linkId)}`));
      await flow.step("the request leaves the pending queue", ad, async () => {
        await ad.reload();
        await settle(ad);
        await ad.getByPlaceholder(/Search name, email, MuID/).fill(muid);
        await settle(ad, 5000);
        const row = ad.getByRole("row").filter({ hasText: fullName });
        const count = await row.count();
        if (count > 0) {
          const text = await row.first().innerText();
          if (/pending/i.test(text)) throw new Error(`row still shows pending: ${text.replace(/\s+/g, " ").slice(0, 200)}`);
          return `row still listed, status: ${text.replace(/\s+/g, " ").slice(-60)}`;
        }
      });
    }
  } finally {
    await flow.finish();
  }
  expect.soft(flow.ok).not.toBe(false);
});
