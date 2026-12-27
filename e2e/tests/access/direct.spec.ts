// Access flow 4 (admin and a learner): a permission given to one person directly, with its refusals (no
// permission, no reason, the same grant twice); the access check and the permissions page saying why; a grant
// scoped to one interest group; a sensitive permission given everywhere only; no escalation by a delegated editor
// and no system role or grant to oneself through a look-alike id (checked through the API: the screens still open
// for Admins only); taking grants back; an expired grant.
import { test } from "@playwright/test";
import { Flow, lit, settle, sql, sqlOne, toast } from "../../lib/flows";
import { A, account, admin, api, choose, general, lastAudit, lookAlike, open, pickPerson, still, until, visit } from "../../lib/access";

const LINKS = "/api/v1/url-shortener/list/";
// The list answers Django's 400 "No URL related data available" on an empty table: allowed, nothing to show.
// Refused is 401 or 403.
const reads = (status: number) => status !== 401 && status !== 403;

test("direct grants, the access check and the permissions page", async ({ browser }) => {
  const flow = new Flow("access-direct", ["admin", "learner"]);
  const me = admin();
  const learner = account("learner");
  const other = account("mulearner");
  try {
    const ad = await open(flow, browser, "admin");
    const le = await open(flow, browser, "learner");
    const before = await api(le, "GET", LINKS);
    flow.note(`the learner's short-link read before any grant: ${before.status}`);

    await flow.step("the give-permission dialog refuses an empty form", ad, async () => {
      await visit(ad, `/people?user=${learner.id}`, "People");
      await ad.getByRole("heading", { level: 2, name: learner.name }).first().waitFor({ timeout: 20_000 });
      await flow.shot(ad, "person");
      await ad.getByRole("button", { name: "Give permission" }).click();
      const dialog = ad.getByRole("dialog");
      await dialog.getByRole("button", { name: "Give permission" }).click();
      await dialog.getByText("Pick a permission.").waitFor();
      await dialog.getByText("Say why they need it.").waitFor();
      await flow.shot(ad, "direct-empty");
    });

    await flow.step("give short_link.view directly with a reason", ad, async () => {
      const dialog = ad.getByRole("dialog");
      await choose(ad, dialog, "Permission", /^short_link\.view/);
      await dialog.getByPlaceholder("Why they need it, and for what").fill("e2e: checks the campaign links this week");
      await flow.shot(ad, "direct-filled");
      await dialog.getByRole("button", { name: "Give permission" }).click();
      await toast(ad, /Permission given\./);
      await ad.getByRole("row").filter({ hasText: "short_link.view" }).filter({ hasText: "e2e: checks" }).waitFor();
      await ad.getByRole("row").filter({ hasText: "short_link.view" }).filter({ hasText: "Given directly" }).first().waitFor();
      await flow.shot(ad, "direct-given");
    });
    const grant = sql(
      `SELECT id, CAST(scope_rule AS CHAR), reason, IFNULL(created_by,'NULL') FROM user_grant
       WHERE user_id = ${lit(learner.id)} AND permission = 'short_link.view'`,
    )[0];
    flow.check("the grant is everywhere, with the reason, by the admin", `everywhere e2e: checks the campaign links this week ${me.id}`, grant?.slice(1).join(" "));
    flow.check("grant.create keeps the reason", "e2e: checks the campaign links this week", lastAudit("grant.create", `AND user_id = ${lit(learner.id)}`)?.[2]);

    await flow.step("the learner reads short links at once; the same grant twice is refused", le, async () => {
      const after = await api(le, "GET", LINKS);
      if (!reads(after.status)) throw new Error(`the learner's short-link read: ${after.status}`);
      const again = await api(ad, "POST", `${A}/people/${learner.id}/grants/`, {
        permission: "short_link.view",
        scope_rule: "everywhere",
        reason: "twice",
      });
      if (again.status !== 400) throw new Error(`a second grant: ${again.status}`);
      return `read ${after.status} (was ${before.status}); a second grant: 400 "${general(again.body)}"`;
    });

    await flow.step("the access check says allowed, and why", ad, async () => {
      await visit(ad, "/check", "Access check");
      await pickPerson(ad, ad.locator("main"), learner.muid, learner.name);
      await choose(ad, ad.locator("main"), "Permission", "short_link.view");
      await ad.getByRole("heading", { level: 2, name: "Allowed" }).waitFor({ timeout: 20_000 });
      await ad.getByText("Because it was given to them directly.").waitFor();
      await flow.shot(ad, "check-allowed");
      await choose(ad, ad.locator("main"), "Permission", "voucher.create");
      await ad.getByRole("heading", { level: 2, name: "Not allowed" }).waitFor({ timeout: 20_000 });
      await ad.getByText(/No role they hold and no direct grant gives it/).waitFor();
      await flow.shot(ad, "check-not-allowed");
    });

    await flow.step("the permissions page lists who holds short_link.view", ad, async () => {
      await visit(ad, "/permissions", "Permissions");
      await ad.getByRole("textbox", { name: "Search permissions" }).fill("short_link.view");
      await ad.getByRole("button", { name: /^short_link\.view/ }).click();
      const sheet = ad.getByRole("dialog");
      await sheet.getByRole("heading", { name: "Roles that grant it" }).waitFor({ timeout: 20_000 });
      await sheet.getByRole("link", { name: learner.name }).first().waitFor();
      await still(sheet);
      await flow.shot(ad, "permission-sheet");
      await ad.keyboard.press("Escape");
      await ad.getByRole("textbox", { name: "Search permissions" }).fill("");
      await choose(ad, ad.locator("main"), "Area", /Access/);
      await ad.getByRole("button", { name: /^access\.edit/ }).waitFor();
      await flow.shot(ad, "permissions-area");
    });

    const ig = sql("SELECT id, name, code FROM interest_group WHERE status = 'active' ORDER BY name LIMIT 1")[0];
    await flow.step("ig.edit given for one interest group decides there only", ad, async () => {
      if (!ig) return "no interest group";
      const given = await api(ad, "POST", `${A}/people/${learner.id}/grants/`, {
        permission: "ig.edit",
        scope_rule: "assigned",
        ig_id: ig[0],
        reason: "e2e: edits one group",
      });
      if (given.status !== 200) throw new Error(`assigned grant: ${given.status} ${general(given.body)}`);
      const there = await api(ad, "GET", `${A}/check/?user=${learner.id}&permission=ig.edit&ig=${ig[0]}`);
      const elsewhere = await api(ad, "GET", `${A}/check/?user=${learner.id}&permission=ig.edit`);
      const allowed = (a: typeof there) => (a.body?.response as Record<string, unknown>)?.allowed;
      if (allowed(there) !== true) throw new Error("not allowed in its own group");
      const scope = (elsewhere.body?.response as Record<string, unknown>)?.scope;
      await visit(ad, `/people?user=${learner.id}`, "People");
      await ad.getByRole("row").filter({ hasText: "ig.edit" }).filter({ hasText: ig[1] }).first().waitFor({ timeout: 20_000 });
      await flow.shot(ad, "assigned-grant");
      return `in ${ig[2]}: allowed; asked without a group: scope ${JSON.stringify(scope)}`;
    });

    await flow.step("an assigned grant without a group, and a sensitive one scoped, are refused", ad, async () => {
      const noGroup = await api(ad, "POST", `${A}/people/${learner.id}/grants/`, {
        permission: "ig.edit",
        scope_rule: "assigned",
        reason: "no group",
      });
      const scoped = await api(ad, "POST", `${A}/people/${learner.id}/grants/`, {
        permission: "access.view",
        scope_rule: "assigned",
        ig_id: ig?.[0],
        reason: "scoped sensitive",
      });
      if (noGroup.status !== 400 || scoped.status !== 400) throw new Error(`${noGroup.status} ${scoped.status}`);
      return `${general(noGroup.body)} | ${general(scoped.body)}`;
    });

    await flow.step("a delegated editor cannot give what they do not hold everywhere", le, async () => {
      for (const permission of ["access.view", "access.edit"]) {
        const r = await api(ad, "POST", `${A}/people/${learner.id}/grants/`, {
          permission,
          scope_rule: "everywhere",
          reason: "e2e: delegated editor check",
        });
        if (r.status !== 200) throw new Error(`${permission}: ${r.status} ${general(r.body)}`);
      }
      const read = await api(le, "GET", `${A}/roles/`);
      const give = await api(le, "POST", `${A}/people/${other.id}/grants/`, {
        permission: "voucher.create",
        scope_rule: "everywhere",
        reason: "escalation",
      });
      const self = await api(le, "POST", `${A}/people/${learner.id}/grants/`, {
        permission: "voucher.create",
        scope_rule: "everywhere",
        reason: "self",
      });
      const system = sqlOne("SELECT id FROM role WHERE kind = 'system' AND scope_kind = 'none' AND title <> 'Admins' ORDER BY title LIMIT 1");
      const systemGive = system ? await api(le, "POST", `${A}/roles/${system}/people/`, { user_id: other.id }) : undefined;
      const alike = await api(le, "POST", `${A}/people/${lookAlike(learner.id)}/grants/`, {
        permission: "location.view",
        scope_rule: "everywhere",
        reason: "self, by a look-alike id",
      });
      await le.goto("/dashboard/management/access");
      await settle(le, 8_000);
      await flow.shot(le, "delegated-editor-screen");
      if (read.status !== 200) throw new Error(`the delegated read: ${read.status}`);
      if (give.status !== 403) throw new Error(`the escalation: ${give.status}`);
      if (self.status !== 403) throw new Error(`a grant to oneself: ${self.status}`);
      if (systemGive && systemGive.status !== 403) throw new Error(`a system role without role.manage: ${systemGive.status}`);
      if (alike.status !== 403) throw new Error(`a grant to oneself by a look-alike id: ${alike.status}`);
      return [
        `read 200; voucher.create to another: 403 "${general(give.body)}"; to self: 403 "${general(self.body)}"`,
        `a system role: ${systemGive ? `403 "${general(systemGive.body)}"` : "no system role to try"}`,
        `to self by a look-alike id: 403 "${general(alike.body)}"; screen: ${new URL(le.url()).pathname}`,
      ].join("; ");
    });

    await flow.step("take every direct grant back from the person page", ad, async () => {
      await visit(ad, `/people?user=${learner.id}`, "People");
      // The grants the person holds, from the database: the page may render again after it loads, so each
      // button is clicked (which waits for it), never counted.
      const held = sql(`SELECT permission FROM user_grant WHERE user_id = ${lit(learner.id)} ORDER BY permission`).map(
        (row) => row[0],
      );
      for (const permission of held) {
        await ad.getByRole("button", { name: `Take ${permission} back` }).click();
        await ad.getByTestId("confirm-dialog-confirm").click();
        await toast(ad, /Permission taken back\./);
        await settle(ad, 3_000);
      }
      await ad.getByText("No permissions given directly.").waitFor({ timeout: 20_000 });
      await flow.shot(ad, "direct-taken-back");
      const after = await api(le, "GET", LINKS);
      if (after.status !== before.status) throw new Error(`the learner's read is ${after.status}, was ${before.status}`);
      return `took back ${held.join(", ")}`;
    });
    flow.check("no direct grant is left", "0", sqlOne(`SELECT COUNT(*) FROM user_grant WHERE user_id = ${lit(learner.id)}`));

    await flow.step("an expired direct grant stops granting within the cache's minute", ad, async () => {
      const given = await api(ad, "POST", `${A}/people/${learner.id}/grants/`, {
        permission: "short_link.view",
        scope_rule: "everywhere",
        reason: "e2e: expiry",
        expires_at: new Date(Date.now() + 3_600_000).toISOString(),
      });
      if (given.status !== 200) throw new Error(`give: ${given.status}`);
      if (!reads((await api(le, "GET", LINKS)).status)) throw new Error("not granted before the end");
      sql(`UPDATE user_grant SET expires_at = UTC_TIMESTAMP() - INTERVAL 1 SECOND WHERE user_id = ${lit(learner.id)}`);
      const took = await until(async () => !reads((await api(le, "GET", LINKS)).status), 90_000, 5_000);
      if (took === undefined) throw new Error("the expired grant still grants after 90 s");
      await visit(ad, `/people?user=${learner.id}`, "People");
      await ad.getByRole("row").filter({ hasText: "short_link.view" }).filter({ hasText: "Expired" }).first().waitFor({ timeout: 20_000 });
      await flow.shot(ad, "direct-expired");
      return `refused ${Math.round(took / 1000)} s after the end`;
    });
  } finally {
    await flow.finish();
  }
});
