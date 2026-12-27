// Flow 2 (profile): the learner edits their social links, their name, and moves to another college; the move
// answers with an info toast that it waits for the campus. Database: socials.github, user.full_name, the new
// college membership unverified.
// Flow 3 (campus-approval): the campus lead opens Campus → Link Verification and verifies that pending
// membership. Database: verified=1. Runs after flow 2 in the same test, since it approves what flow 2 made.
import { expect, test } from "@playwright/test";
import type { Browser, Page } from "@playwright/test";
import { apiCall, Flow, lit, settle, sql, sqlOne, toast } from "../../lib/flows";
import { personas } from "../../lib/personas";

const muidOf = (key: string): string => personas().find((p) => p.key === key)?.muid ?? "";

// The release notes ("What's new") and then a page tour open over pages a persona has not seen; close them.
async function open(flow: Flow, browser: Browser, persona: string): Promise<Page> {
  const page = await flow.open(browser, persona);
  // One handler for both. "Got it" first; the tour then opens (two stacked popovers on some pages, never
  // "stable" for Playwright), so its Skip buttons are clicked with force until none is left.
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
  return page;
}

/** The college the learner moves to: another College of the learner's own district (the edit form lists only
 *  those), preferring the campus lead's verified college when it is one of them. */
function targetCollege(learnerId: string, leadId: string): { id: string; title: string } | undefined {
  const rows = sql(
    `SELECT o.id, o.title, EXISTS (SELECT 1 FROM user_organization_link cl WHERE cl.org_id = o.id
        AND cl.user_id = ${lit(leadId)} AND cl.verified = 1) AS leads
     FROM organization o JOIN user u ON u.id = ${lit(learnerId)}
     WHERE o.org_type = 'College' AND o.district_id = u.district_id
       AND o.id NOT IN (SELECT org_id FROM user_organization_link WHERE user_id = u.id)
     ORDER BY leads DESC, o.title LIMIT 1`,
  );
  return rows[0] ? { id: rows[0][0], title: rows[0][1] } : undefined;
}

test("profile edit and college change, then campus approval", async ({ browser }) => {
  test.setTimeout(6 * 60_000);
  const profile = new Flow("profile", ["learner"]);
  const learnerId = sqlOne(`SELECT id FROM user WHERE muid = ${lit(muidOf("learner"))}`) ?? "";
  const leadId = sqlOne(`SELECT id FROM user WHERE muid = ${lit(muidOf("campus_lead"))}`) ?? "";
  const github = `e2e${Date.now()}`;
  const original = sqlOne(`SELECT full_name FROM user WHERE id = ${lit(learnerId)}`) ?? "Learner";
  const newName = `${original.replace(/ E2E \d+$/, "")} E2E ${String(Date.now()).slice(-6)}`;
  const college = targetCollege(learnerId, leadId);
  let moved = false;
  try {
    const page = await open(profile, browser, "learner");
    const socials = await profile.step("learner edits the GitHub social link", page, async () => {
      await page.goto("/dashboard/profile");
      await settle(page);
      await page.getByRole("button", { name: "Edit social links" }).click();
      await page.getByPlaceholder("GitHub username").fill(github);
      const res = await apiCall(page, "PUT", /\/socials\/edit\/$/, () =>
        page.getByRole("button", { name: "Save", exact: true }).click(),
      );
      if (res.status >= 400) throw new Error(`socials/edit answered ${res.status}`);
      return `socials/edit answered ${res.status}; toast: ${await toast(page, /social links/i)}`;
    });
    if (socials)
      profile.check("socials.github", github, sqlOne(`SELECT github FROM socials WHERE user_id = ${lit(learnerId)}`));

    moved = await profile.step("learner changes name and college in Edit Profile", page, async () => {
      if (!college) throw new Error("no other College in the learner's district to move to");
      await page.getByRole("button", { name: /Edit Profile/ }).first().click();
      const dialog = page.getByRole("dialog", { name: "Edit Profile" });
      await dialog.locator('input[name="full_name"]').fill(newName);
      const org = dialog.getByPlaceholder("Search college / school");
      await org.click();
      await org.fill(college.title);
      await dialog.getByRole("button", { name: college.title, exact: true }).click();
      const change = page.waitForResponse((r) => /\/college\/change-college\/$/.test(new URL(r.url()).pathname));
      const info = toast(page, /campus|approv/i, 45_000);
      const res = await apiCall(page, "PATCH", /\/dashboard\/profile\/$/, () =>
        dialog.getByRole("button", { name: "Save Changes" }).click(),
      );
      if (res.status >= 400) throw new Error(`profile PATCH answered ${res.status}`);
      const moveRes = await change;
      if (moveRes.status() >= 400) throw new Error(`change-college answered ${moveRes.status()}`);
      const infoText = await info;
      await dialog.waitFor({ state: "hidden" });
      await profile.shot(page, "after-college-change");
      return `profile ${res.status}, change-college ${moveRes.status()}; info toast: ${infoText}`;
    });
    profile.check("user.full_name", newName, sqlOne(`SELECT full_name FROM user WHERE id = ${lit(learnerId)}`));
    if (college) {
      profile.check(
        "new college membership: exists, verified=0",
        "1/0",
        sql(
          `SELECT COUNT(*), IFNULL(MAX(verified), '-') FROM user_organization_link
           WHERE user_id = ${lit(learnerId)} AND org_id = ${lit(college.id)}`,
        )
          .map((r) => `${r[0]}/${r[1]}`)
          .join(""),
      );
      profile.note(`moved to ${college.title}`);
    }
  } finally {
    await profile.finish();
  }

  // ── Flow 3: the campus lead approves the pending membership ──────────────────────────────────────────────
  const approval = new Flow("campus-approval", ["campus_lead"]);
  const leadCampus = sqlOne(
    `SELECT o.title FROM user_organization_link l JOIN organization o ON o.id = l.org_id
     WHERE l.user_id = ${lit(leadId)} AND l.verified = 1 AND o.org_type = 'College' ORDER BY l.created_at DESC LIMIT 1`,
  );
  try {
    const page = await open(approval, browser, "campus_lead");
    let listStatus = 0;
    let listMessage = "";
    const listed = await approval.step("campus lead opens Campus → Link Verification", page, async () => {
      page.on("response", async (r) => {
        if (/\/unverified-org-links\/$/.test(new URL(r.url()).pathname) && r.request().method() === "GET") {
          listStatus = r.status();
          listMessage = JSON.stringify(((await r.json().catch(() => ({}))) as { message?: unknown }).message ?? "");
        }
      });
      await page.goto("/dashboard/campus/manage");
      await settle(page);
      await page.getByRole("tab", { name: /Link Verification/ }).click();
      await settle(page);
      await approval.shot(page, "link-verification-tab");
      return `unverified-org-links answered ${listStatus} ${listMessage}`;
    });
    // mulearn-api counts a role only when its link is verified, active and not revoked (platform::held_link).
    const roleHeld = sqlOne(
      `SELECT COUNT(*) FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = ${lit(leadId)}
       AND r.title = 'Campus Lead' AND l.verified = 1 AND l.is_active = 1 AND l.revoked_at IS NULL`,
    );
    if (roleHeld === "0" || !leadCampus) {
      approval.notOffered(
        `not testable with this persona: its Campus Lead link is ${roleHeld === "0" ? "not held (is_active=0)" : "held"} ` +
          `and it has ${leadCampus ? "a" : "no"} verified College membership; unverified-org-links answered ` +
          `${listStatus} ${listMessage}. The dashboard let it open the page (the token's roles claim lists the role).`,
      );
    } else if (listed && moved) {
      const name = sqlOne(`SELECT full_name FROM user WHERE id = ${lit(learnerId)}`) ?? newName;
      const verified = await approval.step("campus lead verifies the learner's pending membership", page, async () => {
        await page.getByRole("button", { name: `View details for ${name}` }).first().click();
        const res = await apiCall(page, "PATCH", /\/unverified-org-links\/[^/]+\/$/, () =>
          page.getByRole("button", { name: "Verify This Member" }).click(),
        );
        if (res.status >= 400) throw new Error(`verify answered ${res.status}`);
        return `verify answered ${res.status}`;
      });
      if (verified)
        approval.check(
          "learner's new college membership: verified=1",
          "1",
          sqlOne(`SELECT verified FROM user_organization_link WHERE user_id = ${lit(learnerId)} AND org_id = ${lit(college?.id ?? "")}`),
        );
    } else approval.skip("campus lead verifies the learner's pending membership");
  } finally {
    await approval.finish();
  }
  expect.soft(profile.ok).not.toBe(false);
  expect.soft(approval.ok).not.toBe(false);
});
