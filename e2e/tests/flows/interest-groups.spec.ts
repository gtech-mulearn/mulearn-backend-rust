// Flow 4: the learner joins an interest group and then leaves it. The dashboard offers this on the profile's
// Basic Details tab (the interest-group pages have no join button): "Edit interest groups", add or remove a
// group, Save (PATCH dashboard/profile/ig-edit/). Database: an active user_ig_link row after joining, none after
// leaving.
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

function activeLinks(userId: string, igName: string): string {
  return sql(
    `SELECT COUNT(*), IFNULL(SUM(l.is_active = 1 AND l.unassigned_at IS NULL), 0) FROM user_ig_link l
     JOIN interest_group ig ON ig.id = l.ig_id WHERE l.user_id = ${lit(userId)} AND ig.name = ${lit(igName)}`,
  )
    .map((r) => `rows=${r[0]} active=${r[1]}`)
    .join("");
}

async function saveGroups(page: Page): Promise<string> {
  const res = await apiCall(page, "PATCH", /\/dashboard\/profile\/ig-edit\/$/, () =>
    page.getByRole("button", { name: "Save", exact: true }).click(),
  );
  if (res.status >= 400) throw new Error(`ig-edit answered ${res.status}`);
  return `ig-edit answered ${res.status}; toast: ${await toast(page, /interest groups updated|failed/i)}`;
}

test("interest groups: join, then leave", async ({ browser }) => {
  test.setTimeout(5 * 60_000);
  const flow = new Flow("interest-groups", ["learner"]);
  const userId = sqlOne(`SELECT id FROM user WHERE muid = ${lit(muidOf("learner"))}`) ?? "";
  let igName = "";
  try {
    const page = await open(flow, browser, "learner");
    const joined = await flow.step("learner adds an interest group on the profile and saves", page, async () => {
      await page.goto("/dashboard/profile");
      await settle(page);
      await page.getByRole("button", { name: "Edit interest groups" }).click();
      // "Add <group>" buttons, but not the header's "Add cover photo": take the first that names a real group.
      const known = new Set(sql("SELECT name FROM interest_group").map((r) => r[0]));
      const labels = await page.getByRole("button", { name: /^Add / }).evaluateAll((els) =>
        els.map((e) => e.getAttribute("aria-label") ?? ""),
      );
      igName = labels.map((l) => l.replace(/^Add /, "")).find((n) => known.has(n)) ?? "";
      if (!igName) throw new Error("no interest group offered to add");
      await page.getByRole("button", { name: `Add ${igName}`, exact: true }).click();
      return `joined one group; ${await saveGroups(page)}`;
    });
    if (joined) {
      flow.check("user_ig_link after joining: one active row", "rows=1 active=1", activeLinks(userId, igName));
      await flow.step("the profile lists the joined group", page, async () => {
        await page.reload();
        await settle(page);
        await page.getByText(igName, { exact: true }).first().waitFor();
      });
    } else flow.skip("the profile lists the joined group");

    const left =
      joined &&
      (await flow.step("learner removes the same group and saves", page, async () => {
        await page.getByRole("button", { name: "Edit interest groups" }).click();
        await page.getByRole("button", { name: `Remove ${igName}`, exact: true }).click();
        return saveGroups(page);
      }));
    if (!joined) flow.skip("learner removes the same group and saves");
    if (left) {
      const got = activeLinks(userId, igName);
      // Leaving may delete the row or end it (is_active=0, unassigned_at set); either way no active row is left.
      flow.check("user_ig_link after leaving: no active row", "active=0", got.replace(/^rows=\d+ /, ""));
      await flow.step("the profile no longer lists the group", page, async () => {
        await page.reload();
        await settle(page);
        await page.getByRole("button", { name: "Edit interest groups" }).waitFor();
        const shown = await page.getByText(igName, { exact: true }).count();
        if (shown > 0) throw new Error("the removed group is still shown on the profile");
        await flow.shot(page, "after-leave");
      });
    } else flow.skip("the profile no longer lists the group");
    flow.note(`group joined and left: ${igName}`);
  } finally {
    await flow.finish();
  }
  expect.soft(flow.ok).not.toBe(false);
});
