// Flow 11: the intern persona holds the Intern role but no team membership, and timesheets and leave need a
// working one. So the intern_lead first onboards the intern into the team they lead (Manage Interns, "Onboard
// Intern"); then the intern logs today's timesheet and asks for a day of leave ten days ahead; the intern_lead
// finds the timesheet and saves a review note (timesheets need no approval), and approves the leave.
// Database: the membership, the timesheet row and its note, the leave row PENDING then APPROVED.
import { type Browser, type Page, expect, test } from "@playwright/test";
import { Flow, apiCall, lit, settle, sql, sqlOne, toast } from "../../lib/flows";
import { personas } from "../../lib/personas";

// sql() talks latin1 by default; muids and names may hold other characters.
const q = (query: string) => sql(`SET NAMES utf8mb4; ${query}`);
const one = (query: string) => sqlOne(`SET NAMES utf8mb4; ${query}`);
const muidOf = (key: string) => personas().find((p) => p.key === key)?.muid ?? "";
const userId = (key: string) => one(`SELECT id FROM user WHERE muid = ${lit(muidOf(key))}`) ?? "";

/** A date in India, `days` from now, as YYYY-MM-DD (the dashboard's intern pages work in IST). */
const istDate = (days = 0) =>
  new Intl.DateTimeFormat("en-CA", { timeZone: "Asia/Kolkata" }).format(new Date(Date.now() + days * 86_400_000));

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

const failOn = (what: string, r: { status: number; body: unknown }) => {
  if (r.status >= 400) throw new Error(`${what} answered ${r.status}: ${JSON.stringify(r.body).slice(0, 300)}`);
};

test("intern timesheet and leave, reviewed by the intern lead", async ({ browser }) => {
  const flow = new Flow("interns", ["intern_lead", "intern"]);
  const intern = userId("intern");
  const lead = userId("intern_lead");
  const internMuid = muidOf("intern");
  const leadTeam = one(
    `SELECT m.team_id FROM user_intern_team_link m WHERE m.user_id = ${lit(lead)} AND m.is_current = 1 AND m.intern_status <> 'INACTIVE' LIMIT 1`,
  );
  const teamLabel = leadTeam ? one(`SELECT CONCAT(name, ' (', code, ')') FROM intern_teams WHERE id = ${lit(leadTeam)}`) : undefined;
  const leaveDay = istDate(10);
  const description = `E2E timesheet ${flow.stamp}: built the flow tests and reviewed the results.`;
  try {
    const ld = await open(flow, browser, "intern_lead");
    const hadTeam = one(`SELECT COUNT(*) FROM user_intern_team_link WHERE user_id = ${lit(intern)} AND is_current = 1`);
    let onboarded = hadTeam !== "0";
    if (!onboarded) {
      onboarded = await flow.step("intern_lead onboards the intern into their team", ld, async () => {
        if (!teamLabel) throw new Error("the intern_lead leads no team");
        await ld.goto("/dashboard/management/manage-interns");
        await settle(ld);
        await ld.getByRole("button", { name: "Onboard Intern" }).click();
        const dialog = ld.getByRole("dialog");
        await dialog.getByPlaceholder("Search intern by name or MUID...").fill(internMuid);
        await dialog.getByText(`@${internMuid}`).first().click({ timeout: 20_000 });
        await dialog.getByRole("combobox").filter({ hasText: "Select Team" }).click();
        await ld.getByRole("option", { name: teamLabel }).click();
        await dialog.locator("#onboard-end-date").fill(istDate(90));
        const r = await apiCall(ld, "POST", /\/manage-interns\/interns\/$/, () =>
          dialog.getByRole("button", { name: "Onboard", exact: true }).click(),
        );
        failOn("onboard", r);
        return (await toast(ld, /./, 5000).catch(() => "")) || undefined;
      });
      if (onboarded) {
        const m = q(
          `SELECT team_id, intern_status, join_date FROM user_intern_team_link WHERE user_id = ${lit(intern)} AND is_current = 1`,
        );
        flow.check("intern has one current membership", 1, m.length);
        flow.check("membership is in the lead's team, ACTIVE, from today", `${leadTeam}|ACTIVE|${istDate()}`, m[0]?.join("|"));
      }
    } else flow.note("the intern already had a current membership; onboarding skipped");

    const it = await open(flow, browser, "intern");
    let timesheetId = "";
    const logged =
      onboarded &&
      (await flow.step("intern submits today's timesheet", it, async () => {
        await it.goto("/dashboard/intern/timesheet");
        await settle(it);
        await it.getByPlaceholder("Hours...").fill("2");
        await it.getByPlaceholder(/Describe your progress/).fill(description);
        const r = await apiCall(it, "POST", /\/dashboard\/intern\/timesheets\/$/, () =>
          it.getByRole("button", { name: "Commit Daily Timesheet" }).click(),
        );
        failOn("timesheet submit", r);
        await flow.shot(it, "timesheet-submitted");
        return (await toast(it, /./, 5000).catch(() => "")) || undefined;
      }));
    if (!onboarded) flow.skip("intern submits today's timesheet");
    if (logged) {
      const t = q(
        `SELECT id, entry_date, hours, team_id FROM intern_daily_timesheet WHERE user_id = ${lit(intern)} AND description = ${lit(description)}`,
      );
      timesheetId = t[0]?.[0] ?? "";
      flow.check("one timesheet row", 1, t.length);
      flow.check("timesheet date, hours and team", `${istDate()}|2.00|${leadTeam}`, t[0]?.slice(1).join("|"));
    }

    const asked =
      onboarded &&
      (await flow.step("intern asks for one day of casual leave ten days ahead", it, async () => {
        await it.goto("/dashboard/intern/leave");
        await settle(it);
        await it.getByRole("combobox").filter({ hasText: "Select leave type..." }).click();
        await it.getByRole("option", { name: /casual/i }).click();
        const dates = it.locator('form input[type="date"]');
        await dates.nth(0).fill(leaveDay);
        await dates.nth(1).fill(leaveDay);
        await it.getByPlaceholder("Briefly explain why you need this leave...").fill(`E2E leave ${flow.stamp}`);
        const r = await apiCall(it, "POST", /\/dashboard\/intern\/leave\/$/, () =>
          it.getByRole("button", { name: "Submit Leave Request" }).click(),
        );
        failOn("leave request", r);
        await flow.shot(it, "leave-requested");
        return (await toast(it, /./, 5000).catch(() => "")) || undefined;
      }));
    if (!onboarded) flow.skip("intern asks for one day of casual leave ten days ahead");
    let leaveId = "";
    if (asked) {
      const l = q(
        `SELECT id, leave_type, start_date, end_date, duration_days, status FROM intern_leave_request WHERE user_id = ${lit(intern)} AND reason = ${lit(`E2E leave ${flow.stamp}`)}`,
      );
      leaveId = l[0]?.[0] ?? "";
      flow.check("one leave row", 1, l.length);
      flow.check("leave type, dates, days and status", `CASUAL|${leaveDay}|${leaveDay}|1|PENDING`, l[0]?.slice(1).join("|"));
    }

    const noted =
      logged &&
      (await flow.step("intern_lead finds the timesheet and saves a review note", ld, async () => {
        await ld.goto("/dashboard/management/manage-interns/timesheets");
        await settle(ld);
        await ld.getByPlaceholder("Exact MUID").fill(internMuid);
        const row = ld.getByRole("row").filter({ hasText: internMuid }).first();
        await row.getByRole("button", { name: "View" }).click({ timeout: 20_000 });
        await ld.getByPlaceholder(/Feedback visible to the intern/).fill(`E2E note ${flow.stamp}`);
        const r = await apiCall(ld, "PATCH", /\/reviews\/timesheets\/[0-9a-f-]+\/review\/$/, () =>
          ld.getByRole("button", { name: "Save Note" }).click(),
        );
        failOn("timesheet note", r);
        return (await toast(ld, /./, 5000).catch(() => "")) || undefined;
      }));
    if (!logged) flow.skip("intern_lead finds the timesheet and saves a review note");
    if (noted) {
      const n = q(`SELECT review_note, reviewed_by FROM intern_daily_timesheet WHERE id = ${lit(timesheetId)}`)[0];
      flow.check("timesheet review note and reviewer", `E2E note ${flow.stamp}|${lead}`, n?.join("|"));
    }

    const approved =
      asked &&
      (await flow.step("intern_lead approves the leave request", ld, async () => {
        await ld.goto("/dashboard/management/manage-interns/leave-reviews");
        await settle(ld);
        await ld.getByPlaceholder("Search by Name or MUID...").fill(internMuid);
        const row = ld.getByRole("row").filter({ hasText: internMuid }).filter({ hasText: /pending/i }).first();
        await row.getByRole("button", { name: "Evaluate" }).click({ timeout: 20_000 });
        await ld.getByPlaceholder("Feedback visible to the intern...").fill(`E2E approve ${flow.stamp}`);
        const r = await apiCall(ld, "PATCH", /\/manage-interns\/leave\/[0-9a-f-]+\/review\/$/, () =>
          ld.getByRole("button", { name: "Approve" }).click(),
        );
        failOn("leave review", r);
        await flow.shot(ld, "leave-approved");
        return (await toast(ld, /./, 5000).catch(() => "")) || undefined;
      }));
    if (!asked) flow.skip("intern_lead approves the leave request");
    if (approved) {
      const a = q(`SELECT status, reviewed_by, review_note FROM intern_leave_request WHERE id = ${lit(leaveId)}`)[0];
      flow.check("leave approved by the lead with the note", `APPROVED|${lead}|E2E approve ${flow.stamp}`, a?.join("|"));
    }
  } finally {
    await flow.finish();
  }
  expect.soft(flow.ok).not.toBe(false);
});
