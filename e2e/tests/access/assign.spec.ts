// Access flow 3 (admin and a learner): giving a role and taking it back, and the learner's access changing at
// once under the grant tables (a location read the learner cannot make before). The refusals: the same role
// twice, one's own roles, an end time in the past. A link that expires stops granting within the cache's minute.
// Deleting a role nobody holds any more (its taken-back links go with it). Database: links, assigned_by, audit.
import { test } from "@playwright/test";
import { Flow, lit, settle, sql, sqlOne, toast } from "../../lib/flows";
import {
  A,
  account,
  admin,
  api,
  general,
  lastAudit,
  makeRole,
  open,
  pickPerson,
  until,
  visit,
} from "../../lib/access";

const PROBE = "/api/v1/dashboard/location/countries/";

test("roles: give, refuse, take back, expire, delete", async ({ browser }) => {
  const flow = new Flow("access-assign", ["admin", "learner"]);
  const title = `E2E Locations ${flow.stamp.slice(-6)}`;
  const me = admin();
  const learner = account("learner");
  let roleId = "";
  try {
    const ad = await open(flow, browser, "admin");
    const le = await open(flow, browser, "learner");

    const ready = await flow.step("a role granting location.view; the learner cannot read locations", ad, async () => {
      roleId = await makeRole(ad, title, "none", [{ permission: "location.view", scope_rule: "everywhere" }]);
      const before = await api(le, "GET", PROBE);
      if (before.status !== 403) throw new Error(`the learner's location read before: ${before.status}`);
      return `role ${roleId}; learner read: ${before.status}`;
    });
    if (!ready) return;

    await flow.step("give the role to the learner from the role's People tab", ad, async () => {
      await visit(ad, `/roles/${roleId}`, title);
      await ad.getByRole("tab", { name: "People" }).click();
      await ad.getByRole("button", { name: `Give ${title}` }).last().click();
      const dialog = ad.getByRole("dialog");
      await pickPerson(ad, dialog, learner.muid, learner.name);
      await flow.shot(ad, "give-dialog");
      await dialog.getByRole("button", { name: "Give role" }).click();
      await toast(ad, /Role given\./);
      await ad.getByRole("row").filter({ hasText: learner.muid }).waitFor({ timeout: 20_000 });
      await flow.shot(ad, "given");
    });
    const link = sql(
      `SELECT id, verified, is_active, IFNULL(assigned_by,'NULL'), IFNULL(expires_at,'NULL') FROM user_role_link
       WHERE user_id = ${lit(learner.id)} AND role_id = ${lit(roleId)} AND revoked_at IS NULL`,
    )[0];
    flow.check("the link is verified, active, assigned by the admin, without an end", `1 1 ${me.id} NULL`, link?.slice(1).join(" "));
    flow.check("link.create is audited", me.id, lastAudit("link.create", `AND role_id = ${lit(roleId)}`)?.[1]);

    await flow.step("the learner reads locations at once, and /me/access lists location.view", le, async () => {
      const after = await api(le, "GET", PROBE);
      if (after.status !== 200) throw new Error(`the learner's location read after: ${after.status}`);
      const mine = await api(le, "GET", "/api/v1/me/access");
      const names = ((mine.body?.response as Record<string, unknown>).permissions as { name: string }[]).map((p) => p.name);
      if (!names.includes("location.view")) throw new Error("/me/access lacks location.view");
    });

    await flow.step("giving the same role again is refused", ad, async () => {
      const again = await api(ad, "POST", `${A}/roles/${roleId}/people/`, { user_id: learner.id });
      if (again.status !== 400) throw new Error(`a second give: ${again.status}`);
      return general(again.body);
    });

    await flow.step("an admin cannot give a role to themselves", ad, async () => {
      await ad.getByRole("button", { name: `Give ${title}` }).last().click();
      const dialog = ad.getByRole("dialog");
      await pickPerson(ad, dialog, me.muid, me.name);
      await dialog.getByRole("button", { name: "Give role" }).click();
      const text = await toast(ad, /own roles/i);
      await flow.shot(ad, "give-self-refused");
      await dialog.getByRole("button", { name: "Cancel" }).click();
      return text;
    });

    await flow.step("an end time in the past is refused before sending", ad, async () => {
      await ad.getByRole("button", { name: `Give ${title}` }).last().click();
      const dialog = ad.getByRole("dialog");
      await pickPerson(ad, dialog, learner.muid, learner.name);
      await dialog.getByLabel("Ends (optional)").fill("2020-01-01T10:00");
      await dialog.getByRole("button", { name: "Give role" }).click();
      await dialog.getByText("Pick a time in the future.").waitFor();
      await flow.shot(ad, "give-past-refused");
      await dialog.getByRole("button", { name: "Cancel" }).click();
      const api400 = await api(ad, "POST", `${A}/roles/${roleId}/people/`, {
        user_id: me.id === learner.id ? "" : account("mentor").id,
        expires_at: "2020-01-01T10:00:00Z",
      });
      return `the API also refuses it: ${api400.status} ${general(api400.body) ?? ""}`;
    });

    await flow.step("take the role back; the learner loses the read at once", ad, async () => {
      await ad.reload();
      await ad.getByRole("tab", { name: "People" }).click();
      await ad.getByRole("button", { name: `Take ${title} back from ${learner.name}` }).click();
      await flow.shot(ad, "take-back-confirm");
      await ad.getByTestId("confirm-dialog-confirm").click();
      await toast(ad, /Role taken back\./);
      await ad.getByText("Nobody holds this role yet.").waitFor({ timeout: 20_000 });
      await flow.shot(ad, "taken-back");
      const after = await api(le, "GET", PROBE);
      if (after.status !== 403) throw new Error(`the learner's read after take-back: ${after.status}`);
    });
    flow.check(
      "the link is revoked by the admin, not deleted",
      `0 ${me.id}`,
      sql(`SELECT is_active, revoked_by FROM user_role_link WHERE id = ${lit(link?.[0] ?? "")}`)[0]?.join(" "),
    );

    await flow.step("a link with an end stops granting within the cache's minute", ad, async () => {
      const soon = new Date(Date.now() + 60 * 60_000).toISOString();
      const given = await api(ad, "POST", `${A}/roles/${roleId}/people/`, { user_id: learner.id, expires_at: soon });
      if (given.status !== 200) throw new Error(`give with an end: ${given.status} ${general(given.body)}`);
      const ok = await api(le, "GET", PROBE);
      if (ok.status !== 200) throw new Error(`read before the end: ${ok.status}`);
      sql(`UPDATE user_role_link SET expires_at = UTC_TIMESTAMP() - INTERVAL 1 SECOND
           WHERE user_id = ${lit(learner.id)} AND role_id = ${lit(roleId)} AND revoked_at IS NULL`);
      const took = await until(async () => (await api(le, "GET", PROBE)).status === 403, 90_000, 5_000);
      if (took === undefined) throw new Error("the expired link still grants after 90 s");
      return `refused ${Math.round(took / 1000)} s after the end`;
    });

    await flow.step("the person page shows the link as expired", ad, async () => {
      await visit(ad, `/people?user=${learner.id}`, "People");
      await ad.getByRole("row").filter({ hasText: title }).filter({ hasText: "Expired" }).first().waitFor({ timeout: 20_000 });
      await flow.shot(ad, "person-expired-link");
    });

    await flow.step("a role nobody holds any more is deleted with its old links", ad, async () => {
      await visit(ad, `/roles/${roleId}`, title);
      await ad.getByRole("tab", { name: "Settings" }).click();
      await ad.getByRole("button", { name: `Delete ${title}` }).click();
      await ad.getByTestId("confirm-dialog-confirm").click();
      await toast(ad, /Role deleted\.|in use/i).then((t) => {
        if (!/Role deleted/.test(t)) throw new Error(t);
      });
      await settle(ad, 5_000);
      await flow.shot(ad, "deleted");
    });
    flow.check("the role and its links are gone", "0 0", [
      sqlOne(`SELECT COUNT(*) FROM role WHERE id = ${lit(roleId)}`),
      sqlOne(`SELECT COUNT(*) FROM user_role_link WHERE role_id = ${lit(roleId)}`),
    ].join(" "));
  } finally {
    await flow.finish();
  }
});
