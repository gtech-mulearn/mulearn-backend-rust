// Flow 5: the learner creates a learning circle, the mulearner asks to join it, the creator accepts the request
// in the circle's "Join Requests" list and then sees the new member. Database: the circle row, the creator's
// lead link, the joiner's link pending and then accepted.
import { expect, test } from "@playwright/test";
import type { Browser, Page } from "@playwright/test";
import { apiCall, Flow, lit, settle, sql, sqlOne, toast } from "../../lib/flows";
import { personas } from "../../lib/personas";

// The release notes ("What's new") and then a page tour open over pages a persona has not seen; close them
// whenever they show.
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

const muidOf = (key: string): string => personas().find((p) => p.key === key)?.muid ?? "";
const userIdOf = (key: string): string => sqlOne(`SELECT id FROM user WHERE muid = ${lit(muidOf(key))}`) ?? "";

test("learning circle: create, join, accept, see member", async ({ browser }) => {
  test.setTimeout(5 * 60_000);
  const flow = new Flow("learning-circle", ["learner", "mulearner"]);
  const title = flow.stamp;
  const learnerId = userIdOf("learner");
  const joinerId = userIdOf("mulearner");
  const joinerName = sqlOne(`SELECT full_name FROM user WHERE id = ${lit(joinerId)}`) ?? "";
  // The learner's own interest group, so the create form's choice is one they belong to.
  const igName = sqlOne(
    `SELECT ig.name FROM user_ig_link l JOIN interest_group ig ON ig.id = l.ig_id
     WHERE l.user_id = ${lit(learnerId)} AND l.is_active = 1 ORDER BY l.created_at LIMIT 1`,
  );
  let circleId: string | undefined;
  // mulearn-api places a circle only in an organisation the creator is a verified member of
  // (crates/circles/src/circles/form.rs NOT_VERIFIED); the form offers only the profile's college.
  const verifiedCollege = sqlOne(
    `SELECT COUNT(*) FROM user_organization_link l JOIN organization o ON o.id = l.org_id
     WHERE l.user_id = ${lit(learnerId)} AND l.verified = 1 AND o.org_type = 'College'`,
  );
  if (verifiedCollege === "0")
    flow.note(
      "precondition: the learner has no verified College membership (flow 2 moved it and it waits for the " +
        "campus), so a create in the college the form offers is refused",
    );
  try {
    const lead = await open(flow, browser, "learner");
    const created = await flow.step("learner creates a circle from the Learning Circles page", lead, async () => {
      await lead.goto("/dashboard/learning-circle");
      await lead.getByRole("button", { name: "Create Circle" }).first().click();
      const dialog = lead.getByRole("dialog");
      await dialog.locator("select#ig").selectOption(igName ? { label: igName } : { index: 1 });
      await dialog.locator("select#org").selectOption({ index: 1 });
      await dialog.locator("#title").fill(title);
      await dialog.locator("#description").fill("Made by the e2e write-flow test.");
      const res = await apiCall(lead, "POST", /\/learningcircle\/create\/$/, () =>
        dialog.getByRole("button", { name: "Create Circle" }).click(),
      );
      if (res.status >= 400) {
        const shown = await dialog.locator("p.text-destructive").allInnerTexts();
        throw new Error(`create answered ${res.status} ${JSON.stringify(res.body)}; the form shows: ${shown.join(" | ")}`);
      }
      await dialog.waitFor({ state: "hidden" });
      circleId = sqlOne(`SELECT id FROM learning_circle WHERE title = ${lit(title)}`);
      if (!circleId) throw new Error("no learning_circle row with the new title");
      return `create answered ${res.status}`;
    });
    if (circleId) {
      const row = sql(
        `SELECT c.created_by = ${lit(learnerId)}, c.org_id IS NOT NULL, l.lead, l.accepted
         FROM learning_circle c LEFT JOIN user_circle_link l ON l.circle_id = c.id AND l.user_id = ${lit(learnerId)}
         WHERE c.id = ${lit(circleId)}`,
      )[0];
      flow.check("learning_circle row: created_by is the learner", "1", row?.[0]);
      flow.check("learning_circle row: org_id set (the learner's college)", "1", row?.[1]);
      flow.check("creator's user_circle_link: lead=1 accepted=1", "1/1", `${row?.[2]}/${row?.[3]}`);
    }

    const joiner = await open(flow, browser, "mulearner");
    const joined =
      created &&
      (await flow.step("mulearner opens the circle and asks to join", joiner, async () => {
        await joiner.goto(`/dashboard/learning-circle/${circleId}`);
        const res = await apiCall(joiner, "POST", /\/learningcircle\/join\//, () =>
          joiner.getByRole("button", { name: "Join Circle" }).click(),
        );
        if (res.status >= 400) throw new Error(`join answered ${res.status}`);
        await joiner.getByText(/Requested|Joined as Member/).first().waitFor();
        return `join answered ${res.status}`;
      }));
    if (!created) flow.skip("mulearner opens the circle and asks to join");
    if (joined) {
      flow.check(
        "mulearner's user_circle_link after the request: exists, not yet accepted",
        "1/pending",
        sql(
          `SELECT COUNT(*), IFNULL(MAX(accepted), 'pending') FROM user_circle_link
           WHERE circle_id = ${lit(circleId ?? "")} AND user_id = ${lit(joinerId)}`,
        )
          .map((r) => `${r[0]}/${r[1] === "0" ? "pending" : r[1]}`)
          .join(""),
      );
    }

    const accepted =
      joined &&
      (await flow.step("creator accepts the request under Join Requests", lead, async () => {
        await lead.goto(`/dashboard/learning-circle/${circleId}`);
        await settle(lead);
        await lead.getByRole("button", { name: /Join Requests/ }).click();
        const row = lead.locator("div").filter({ hasText: joinerName }).filter({ has: lead.getByTitle("Accept request") });
        const res = await apiCall(lead, "PATCH", /\/learningcircle\/join\//, () =>
          row.last().getByTitle("Accept request").click(),
        );
        if (res.status >= 400) throw new Error(`accept answered ${res.status}`);
        return `accept answered ${res.status}; toast: ${await toast(lead, /accepted|updated/i)}`;
      }));
    if (!joined) flow.skip("creator accepts the request under Join Requests");
    if (accepted) {
      flow.check(
        "mulearner's user_circle_link after accept: accepted=1",
        "1",
        sqlOne(
          `SELECT accepted FROM user_circle_link WHERE circle_id = ${lit(circleId ?? "")} AND user_id = ${lit(joinerId)}`,
        ),
      );
    }

    if (accepted) {
      await flow.step("creator sees the new member in the member list", lead, async () => {
        await lead.reload();
        await settle(lead);
        await lead.getByText(joinerName, { exact: false }).first().waitFor();
        await flow.shot(lead, "creator-sees-member");
      });
    } else flow.skip("creator sees the new member in the member list");
  } finally {
    await flow.finish();
  }
  expect.soft(flow.ok).not.toBe(false);
});
