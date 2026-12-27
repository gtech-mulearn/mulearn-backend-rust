// Access flow 2 (admin): the overview, the roles list and its filters, the Admins, label and system role pages,
// creating a role (its refusals first), choosing its grants with the impact preview, a scoped role whose
// permissions must fit its scope, renaming (and the refusal of a reserved title), and deleting. Database: the
// role, grant and audit rows each write leaves.
import { expect, test } from "@playwright/test";
import { Flow, lit, settle, sql, sqlOne, toast } from "../../lib/flows";
import { A, admin, api, auditCount, choose, expectEq, general, lastAudit, open, visit } from "../../lib/access";

test("roles: list, views, create, grants, scope fit, rename, delete", async ({ browser }) => {
  const flow = new Flow("access-roles", ["admin"]);
  const title = `E2E Reviewer ${flow.stamp.slice(-6)}`;
  const igTitle = `E2E IG Helper ${flow.stamp.slice(-6)}`;
  const me = admin();
  let roleId = "";
  let igRoleId = "";
  try {
    const ad = await open(flow, browser, "admin");

    await flow.step("the overview shows the counts and the seed in recent changes", ad, async () => {
      await visit(ad, "", "Access control");
      await ad.getByText("Roles held").waitFor();
      await ad.getByText("Filled the grant tables from the code").first().waitFor({ timeout: 20_000 });
      await flow.shot(ad, "overview");
    });

    await flow.step("the roles list filters by kind and searches", ad, async () => {
      await visit(ad, "/roles", "Roles");
      const kinds = sql("SELECT CAST(kind AS CHAR), COUNT(*) FROM role GROUP BY kind");
      const count = (k: string) => kinds.find((r) => r[0] === k)?.[1] ?? "0";
      await ad.getByRole("button", { name: `System · ${count("system")}` }).waitFor();
      await flow.shot(ad, "roles-all");
      await ad.getByRole("button", { name: `Labels · ${count("label")}` }).click();
      await flow.shot(ad, "roles-labels");
      await ad.getByRole("button", { name: /^All · / }).click();
      await ad.getByRole("textbox", { name: "Search roles" }).fill("Campus Lead");
      await ad.getByRole("link", { name: "Campus Lead", exact: true }).waitFor();
      await flow.shot(ad, "roles-search");
      return `system ${count("system")}, access ${count("access")}, label ${count("label")}`;
    });

    await flow.step("the Admins role is read-only", ad, async () => {
      const id = sqlOne("SELECT id FROM role WHERE title = 'Admins'");
      await visit(ad, `/roles/${id}`, "Admins");
      await ad.getByText("Read-only", { exact: true }).waitFor();
      await ad.getByText(/The Admins role always holds every permission/).waitFor();
      if (await ad.getByRole("button", { name: "Give Admins" }).count()) throw new Error("Admins offers Give");
      await flow.shot(ad, "admins-permissions");
      await ad.getByRole("tab", { name: "Settings" }).click();
      await ad.getByText("System roles keep their name.").waitFor();
      await expect(ad.getByRole("button", { name: "Delete Admins" })).toBeDisabled();
      await flow.shot(ad, "admins-settings");
    });

    await flow.step("a label role grants nothing", ad, async () => {
      const row = sql("SELECT id, title FROM role WHERE kind = 'label' ORDER BY title LIMIT 1")[0];
      if (!row) return "no label role in this database";
      await visit(ad, `/roles/${row[0]}`, row[1]);
      await ad.getByText(/is a label: boards, ranks and member lists read it/).waitFor();
      await flow.shot(ad, "label-role");
      return row[1];
    });

    await flow.step("a role that only marks accounts takes no grants", ad, async () => {
      const id = sqlOne("SELECT id FROM role WHERE title = 'Student'");
      if (!id) return "no Student role in this database";
      await visit(ad, `/roles/${id}`, "Student");
      await ad.getByText(/Student only marks accounts/).waitFor();
      if (await ad.getByRole("checkbox", { name: /^Grant / }).count()) throw new Error("Student offers grant checkboxes");
      await flow.shot(ad, "marker-role");
      const r = await api(ad, "PUT", `${A}/roles/${id}/grants/`, {
        grants: [{ permission: "location.view", scope_rule: "everywhere" }],
      });
      if (r.status !== 400) throw new Error(`a grant on Student: ${r.status}`);
      flow.check("Student still grants nothing", "0", sqlOne(`SELECT COUNT(*) FROM role_grant WHERE role_id = ${lit(id)}`));
      return general(r.body);
    });

    await flow.step("a system role keeps its key, its grants stay editable", ad, async () => {
      const id = sqlOne("SELECT id FROM role WHERE title = 'Campus Lead'");
      await visit(ad, `/roles/${id}`, "Campus Lead");
      await ad.getByText("Key is fixed").waitFor();
      await ad.getByText("Used as data").waitFor();
      await ad.getByRole("checkbox").first().waitFor();
      await flow.shot(ad, "system-role");
      await ad.getByRole("tab", { name: "Settings" }).click();
      await expect(ad.getByRole("button", { name: "Delete Campus Lead" })).toBeDisabled();
      await ad.getByText(/System roles can't be deleted/).waitFor();
      await flow.shot(ad, "system-role-settings");
    });

    await flow.step("create refuses an empty name, then a reserved title", ad, async () => {
      await visit(ad, "/roles", "Roles");
      await ad.getByRole("button", { name: "Create role" }).click();
      const dialog = ad.getByRole("dialog");
      await dialog.getByRole("button", { name: "Create role" }).click();
      await dialog.getByText("Give the role a name.").waitFor();
      await flow.shot(ad, "create-empty");
      await dialog.getByLabel("Name").fill("campus lead");
      await dialog.getByRole("button", { name: "Create role" }).click();
      const text = await toast(ad, /reserved|already exists/i);
      await flow.shot(ad, "create-reserved");
      await dialog.getByRole("button", { name: "Cancel" }).click();
      return text;
    });

    roleId = "";
    const made = await flow.step("create an access role", ad, async () => {
      await ad.getByRole("button", { name: "Create role" }).click();
      const dialog = ad.getByRole("dialog");
      await dialog.getByLabel("Name").fill(title);
      await dialog.getByLabel("Description").fill("Reviews locations and short links in the e2e run");
      await dialog.getByRole("button", { name: "Create role" }).click();
      await toast(ad, /Role created\./);
      await ad.waitForURL(/\/access\/roles\/[0-9a-f-]{36}$/);
      roleId = ad.url().split("/").pop() ?? "";
      await ad.getByRole("heading", { level: 1, name: title }).waitFor();
      await flow.shot(ad, "created");
    });
    if (made) {
      const row = sql(`SELECT CAST(kind AS CHAR), CAST(scope_kind AS CHAR), is_locked, role_key FROM role WHERE id = ${lit(roleId)}`)[0];
      flow.check("the role is an unlocked access role, given everywhere", "access none 0", row?.slice(0, 3).join(" "));
      flow.check("its key comes from the title", true, /^e2e_reviewer_/.test(row?.[3] ?? ""));
      flow.check("role.create is audited by the admin", me.id, lastAudit("role.create", `AND role_id = ${lit(roleId)}`)?.[1]);
    }

    const granted =
      made &&
      (await flow.step("tick two permissions, preview the impact, save with a reason", ad, async () => {
        const search = ad.getByRole("textbox", { name: "Search permissions" });
        for (const p of ["location.view", "short_link.view"]) {
          await search.fill(p);
          await ad.getByRole("checkbox", { name: `Grant ${p}` }).click();
        }
        await search.fill("");
        await ad.getByText("2 changes not saved").waitFor();
        await flow.shot(ad, "grants-draft");
        await ad.getByRole("button", { name: "Preview impact" }).click();
        const dialog = ad.getByRole("dialog", { name: `Review changes to ${title}` });
        await dialog.getByRole("list", { name: "Changes" }).waitFor({ timeout: 20_000 });
        await dialog.getByText(/0 people hold this role/).waitFor();
        await dialog.getByPlaceholder("Why this role changes").fill("e2e: reviewers see locations and links");
        await flow.shot(ad, "grants-preview");
        await dialog.getByRole("button", { name: "Save grants" }).click();
        await toast(ad, /Grants saved\./);
        await flow.shot(ad, "grants-saved");
      }));
    if (granted) {
      const rows = sql(`SELECT permission, CAST(scope_rule AS CHAR) FROM role_grant WHERE role_id = ${lit(roleId)} ORDER BY permission`);
      flow.check("the role grants exactly the two, everywhere", "location.view:everywhere short_link.view:everywhere", rows.map((r) => r.join(":")).join(" "));
      flow.check("role.grants keeps the reason", "e2e: reviewers see locations and links", lastAudit("role.grants", `AND role_id = ${lit(roleId)}`)?.[2]);
    }

    await flow.step("the preview says when nothing changes", ad, async () => {
      const r = await api(ad, "POST", `${A}/roles/${roleId}/grants/preview/`, {
        grants: [
          { permission: "location.view", scope_rule: "everywhere" },
          { permission: "short_link.view", scope_rule: "everywhere" },
        ],
      });
      const resp = r.body?.response as Record<string, unknown[]>;
      expectEq("an unchanged preview", [0, 0, 0], [resp.added.length, resp.removed.length, resp.changed.length]);
    });

    await flow.step("an interest-group role takes only what fits its scope", ad, async () => {
      await visit(ad, "/roles", "Roles");
      await ad.getByRole("button", { name: "Create role" }).click();
      const dialog = ad.getByRole("dialog");
      await dialog.getByLabel("Name").fill(igTitle);
      await choose(ad, dialog, "Given at", "Interest group");
      await dialog.getByRole("button", { name: "Create role" }).click();
      await toast(ad, /Role created\./);
      await ad.waitForURL(/\/access\/roles\/[0-9a-f-]{36}$/);
      igRoleId = ad.url().split("/").pop() ?? "";
      const search = ad.getByRole("textbox", { name: "Search permissions" });
      await search.fill("location.view");
      await expect(ad.getByRole("checkbox", { name: "Grant location.view" })).toBeDisabled();
      await ad.getByText(/can't be given on a role of this kind/).first().waitFor();
      await flow.shot(ad, "ig-role-unfit");
      await search.fill("access.view");
      await expect(ad.getByRole("checkbox", { name: "Grant access.view" })).toBeDisabled();
      await search.fill("ig.edit");
      await ad.getByRole("checkbox", { name: "Grant ig.edit" }).click();
      await ad.getByRole("combobox", { name: "How far ig.edit reaches" }).waitFor();
      await flow.shot(ad, "ig-role-scoped-grant");
      await ad.getByRole("button", { name: "Discard" }).click();
      const bad = await api(ad, "PUT", `${A}/roles/${igRoleId}/grants/`, {
        grants: [{ permission: "location.view", scope_rule: "everywhere" }],
      });
      if (bad.status !== 400) throw new Error(`an unfit grant through the API: ${bad.status}`);
      const sensitive = await api(ad, "PUT", `${A}/roles/${igRoleId}/grants/`, {
        grants: [{ permission: "access.view", scope_rule: "assigned" }],
      });
      if (sensitive.status !== 400) throw new Error(`a sensitive grant on a scoped role: ${sensitive.status}`);
      return `${general(bad.body)} | ${general(sensitive.body)}`;
    });

    await flow.step("rename the role, then refuse a reserved title", ad, async () => {
      await visit(ad, `/roles/${roleId}`, title);
      await ad.getByRole("tab", { name: "Settings" }).click();
      const name = ad.getByLabel("Name");
      await name.fill(`${title} renamed`);
      await ad.getByRole("button", { name: "Save changes" }).click();
      await toast(ad, /Role updated\./);
      await ad.getByRole("heading", { level: 1, name: `${title} renamed` }).waitFor();
      await flow.shot(ad, "renamed");
      await name.fill("Admins");
      await ad.getByRole("button", { name: "Save changes" }).click();
      const text = await toast(ad, /reserved|already exists/i);
      await flow.shot(ad, "rename-reserved");
      return text;
    });
    flow.check("the title is the renamed one", `${title} renamed`, sqlOne(`SELECT title FROM role WHERE id = ${lit(roleId)}`));
    flow.check("its key did not change", true, /^e2e_reviewer_/.test(sqlOne(`SELECT role_key FROM role WHERE id = ${lit(roleId)}`) ?? ""));

    await flow.step("delete the interest-group role", ad, async () => {
      await visit(ad, `/roles/${igRoleId}`, igTitle);
      await ad.getByRole("tab", { name: "Settings" }).click();
      await ad.getByRole("button", { name: `Delete ${igTitle}` }).click();
      await ad.getByTestId("confirm-dialog-confirm").click();
      await toast(ad, /Role deleted\./);
      await ad.waitForURL(/\/access\/roles$/);
      await settle(ad, 5_000);
      await flow.shot(ad, "deleted");
    });
    flow.check("the deleted role is gone", "0", sqlOne(`SELECT COUNT(*) FROM role WHERE id = ${lit(igRoleId)}`));
    flow.check("role.delete is audited", 1, auditCount(`action = 'role.delete' AND role_id = ${lit(igRoleId)}`));
    flow.note(`role kept for the next flows: ${roleId}`);
  } finally {
    await flow.finish();
  }
});
