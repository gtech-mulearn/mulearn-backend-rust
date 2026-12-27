// Access flow 5 (admin): the audit log, its filters and an entry's details; undo of a role given, of a role taken
// back and of a grant change; the refusal to undo an entry whose state changed since; a role's History tab.
// Database: each undo writes its own audit row (undoes) and puts back exactly the state the entry changed.
import { test } from "@playwright/test";
import { Flow, lit, settle, sql, sqlOne, toast } from "../../lib/flows";
import { A, account, admin, api, auditCount, general, makeRole, open, still, visit } from "../../lib/access";

test("audit log: filters, details, undo and its refusals", async ({ browser }) => {
  const flow = new Flow("access-audit", ["admin"]);
  const title = `E2E Undo ${flow.stamp.slice(-6)}`;
  const me = admin();
  const learner = account("learner");
  let roleId = "";
  try {
    const ad = await open(flow, browser, "admin");
    const linkOf = () =>
      sql(`SELECT id, IFNULL(revoked_at,'NULL') FROM user_role_link WHERE user_id = ${lit(learner.id)} AND role_id = ${lit(roleId)}`)[0];

    await flow.step("the audit log lists changes and filters by kind", ad, async () => {
      roleId = await makeRole(ad, title, "none", [{ permission: "location.view", scope_rule: "everywhere" }]);
      const given = await api(ad, "POST", `${A}/roles/${roleId}/people/`, { user_id: learner.id });
      if (given.status !== 200) throw new Error(`give: ${given.status} ${general(given.body)}`);
      await visit(ad, "/audit", "Audit log");
      await ad.getByRole("row").filter({ hasText: `Gave ${title} to ${learner.name}` }).first().waitFor({ timeout: 20_000 });
      await flow.shot(ad, "audit-all");
      await ad.getByRole("button", { name: "Grants changed" }).click();
      await ad.getByRole("row").filter({ hasText: `Changed what ${title} allows` }).first().waitFor({ timeout: 20_000 });
      await flow.shot(ad, "audit-grants-filter");
      await ad.getByRole("button", { name: "All", exact: true }).click();
    });

    await flow.step("an entry's details show the state before and after", ad, async () => {
      await ad.getByRole("button", { name: `Details: Gave ${title} to ${learner.name}` }).first().click();
      const sheet = ad.getByRole("dialog");
      await sheet.getByText("After").first().waitFor();
      await still(sheet);
      await flow.shot(ad, "audit-details");
      await ad.keyboard.press("Escape");
    });

    await flow.step("undo the role given: the link is taken back", ad, async () => {
      await ad.getByRole("button", { name: `Undo: Gave ${title} to ${learner.name}` }).first().click();
      await flow.shot(ad, "undo-confirm");
      await ad.getByTestId("confirm-dialog-confirm").click();
      await toast(ad, /Undone\./);
      await settle(ad, 5_000);
      await ad.getByRole("row").filter({ hasText: `Undid: Took ${title} back from ${learner.name}` }).first().waitFor({ timeout: 20_000 });
      await flow.shot(ad, "undone");
    });
    flow.check("the link is revoked", true, linkOf()?.[1] !== "NULL");
    flow.check("the undo names the entry it undoes", 1, auditCount(`action = 'link.revoke' AND role_id = ${lit(roleId)} AND undoes IS NOT NULL`));

    await flow.step("an undone entry offers no second undo, and the API refuses one", ad, async () => {
      const entry = sqlOne(`SELECT id FROM access_audit WHERE action = 'link.create' AND role_id = ${lit(roleId)} ORDER BY created_at LIMIT 1`);
      const again = await api(ad, "POST", `${A}/audit/${entry}/undo/`, {});
      if (again.status !== 400) throw new Error(`a second undo: ${again.status}`);
      const undoEntry = sqlOne(`SELECT id FROM access_audit WHERE undoes = ${lit(entry ?? "")}`);
      const ofUndo = await api(ad, "POST", `${A}/audit/${undoEntry}/undo/`, {});
      if (ofUndo.status !== 400) throw new Error(`undo of an undo: ${ofUndo.status}`);
      return `${general(again.body)} | ${general(ofUndo.body)}`;
    });

    await flow.step("an entry whose state changed since is refused", ad, async () => {
      const first = await api(ad, "POST", `${A}/roles/${roleId}/people/`, { user_id: learner.id });
      if (first.status !== 200) throw new Error(`give: ${first.status} ${general(first.body)}`);
      const gave = sqlOne(`SELECT id FROM access_audit WHERE action = 'link.create' AND role_id = ${lit(roleId)} ORDER BY created_at DESC LIMIT 1`);
      const link = linkOf()?.[0];
      const back = await api(ad, "DELETE", `${A}/roles/${roleId}/people/${link}/`);
      if (back.status !== 200) throw new Error(`take back: ${back.status}`);
      await visit(ad, "/audit", "Audit log");
      const r = await api(ad, "POST", `${A}/audit/${gave}/undo/`, {});
      if (r.status !== 400) throw new Error(`undo of a changed entry: ${r.status}`);
      return general(r.body);
    });

    await flow.step("undo the take-back: the link holds again", ad, async () => {
      await ad.reload();
      await settle(ad, 5_000);
      await ad.getByRole("button", { name: `Undo: Took ${title} back from ${learner.name}` }).first().click();
      await ad.getByTestId("confirm-dialog-confirm").click();
      await toast(ad, /Undone\./);
      await flow.shot(ad, "undo-take-back");
    });
    flow.check("the link holds again", "NULL", linkOf()?.[1]);

    await flow.step("undo a grant change from the role's History tab", ad, async () => {
      const saved = await api(ad, "PUT", `${A}/roles/${roleId}/grants/`, {
        grants: [{ permission: "short_link.view", scope_rule: "everywhere" }],
        reason: "e2e: swap",
      });
      if (saved.status !== 200) throw new Error(`save: ${saved.status}`);
      await visit(ad, `/roles/${roleId}`, title);
      await ad.getByRole("tab", { name: "History" }).click();
      await ad.getByRole("row").filter({ hasText: `Changed what ${title} allows` }).first().waitFor({ timeout: 20_000 });
      await flow.shot(ad, "history");
      await ad.getByRole("button", { name: `Undo: Changed what ${title} allows` }).first().click();
      await ad.getByTestId("confirm-dialog-confirm").click();
      await toast(ad, /Undone\./);
      await flow.shot(ad, "history-undone");
    });
    flow.check(
      "the grants are back to location.view",
      "location.view",
      sql(`SELECT permission FROM role_grant WHERE role_id = ${lit(roleId)} ORDER BY permission`).map((r) => r[0]).join(" "),
    );
    flow.check("every undo was made by the admin", "0", sqlOne(`SELECT COUNT(*) FROM access_audit WHERE undoes IS NOT NULL AND role_id = ${lit(roleId)} AND actor_id <> ${lit(me.id)}`));
  } finally {
    await flow.finish();
  }
});
