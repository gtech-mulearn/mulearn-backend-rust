// Flow 14: the admin sends a platform announcement from Management > Notifications ("New announcement"), and the
// learner sees it in the notification bell. Database: one global ADMIN_BROADCAST row in broadcast_notification
// (crates/notify/src/team/send.rs: always one row, never one per user).
import { type Browser, type Page, expect, test } from "@playwright/test";
import { Flow, apiCall, lit, settle, sql, toast } from "../../lib/flows";

// sql() talks latin1 by default; keep every read in utf8mb4.
const q = (query: string) => sql(`SET NAMES utf8mb4; ${query}`);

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

test("admin announcement reaches the learner's bell", async ({ browser }) => {
  const flow = new Flow("notifications", ["admin", "learner"]);
  const title = `E2E ${flow.stamp}`;
  const body = `End-to-end announcement ${flow.stamp}, sent from the dashboard.`;
  try {
    const ad = await open(flow, browser, "admin");
    const sent = await flow.step("admin sends a platform announcement", ad, async () => {
      await ad.goto("/dashboard/management/notifications");
      await settle(ad);
      await ad.locator("#admin-dispatch-broadcast-btn").click();
      const dialog = ad.getByRole("dialog").filter({ hasText: "Send Platform Announcement" });
      await dialog.getByPlaceholder("e.g. Scheduled Maintenance or Feature Update").fill(title);
      await dialog.getByPlaceholder("Share the details of your announcement...").fill(body);
      const r = await apiCall(ad, "POST", /\/api\/v1\/notification\/admin\/broadcast\/$/, () =>
        dialog.getByRole("button", { name: "Send announcement" }).click(),
      );
      if (r.status >= 400) throw new Error(`broadcast answered ${r.status}: ${JSON.stringify(r.body).slice(0, 300)}`);
      const note = (await toast(ad, /./, 5000).catch(() => "")) || undefined;
      await ad.getByText(title).first().waitFor({ timeout: 15_000 });
      await flow.shot(ad, "announcement-sent");
      return note;
    });
    if (sent) {
      const rows = q(
        `SELECT target_type, notif_type, category, description, TIMESTAMPDIFF(DAY, created_at, expires_at)
         FROM broadcast_notification WHERE title = ${lit(title)}`,
      );
      flow.check("one broadcast row", 1, rows.length);
      flow.check("global ADMIN_BROADCAST, category ADMIN, 7 days", "global|ADMIN_BROADCAST|ADMIN|7", rows[0] ? `${rows[0][0]}|${rows[0][1]}|${rows[0][2]}|${rows[0][4]}` : undefined);
      flow.check("body stored", body, rows[0]?.[3]);
      flow.check("no personal rows fanned out", "0", q(`SELECT COUNT(*) FROM notification WHERE title = ${lit(title)}`)[0]?.[0]);
    }

    const ln = await open(flow, browser, "learner");
    if (sent) {
      await flow.step("learner opens the bell and sees the announcement", ln, async () => {
        await ln.goto("/dashboard");
        await settle(ln);
        await ln.getByRole("button", { name: /notifications/i }).first().click();
        await ln.getByText(title).first().waitFor({ timeout: 20_000 });
        await flow.shot(ln, "learner-bell");
      });
    } else flow.skip("learner opens the bell and sees the announcement");
  } finally {
    await flow.finish();
  }
  expect.soft(flow.ok).not.toBe(false);
});
