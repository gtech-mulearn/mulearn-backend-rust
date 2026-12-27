// Access flow 1: every persona, under the seeded grant tables (MULEARN_RS_ACCESS_SOURCE=grants). For each: what
// /me/access says it may do, whether the Access control screens open (Admins only; others are sent back with
// ?unauthorized=true), and that the editor's API refuses it a read and a write unless it is an Admin. Writes
// out/access/persona-matrix.json for the report.
import { test } from "@playwright/test";
import { Flow, settle } from "../../lib/flows";
import { A, ME, UI, api, general, open } from "../../lib/access";
import { personas, writeOut } from "../../lib/personas";

type Row = {
  key: string;
  label: string;
  permissions: { name: string; scope: unknown }[];
  screen: string;
  read: number;
  write: number;
  writeMessage?: string;
};

test("every persona's access under the seeded grants", async ({ browser }) => {
  const all = personas().filter((p) => !p.missing && p.muid);
  const flow = new Flow("access-personas", all.map((p) => p.key));
  const matrix: Row[] = [];
  try {
    for (const p of all) {
      let page;
      try {
        page = await open(flow, browser, p.key);
      } catch (err) {
        flow.note(`${p.key}: could not open a session (${String(err).slice(0, 120)})`);
        continue;
      }
      const isAdmin = p.key === "admin";
      const row: Row = { key: p.key, label: p.label, permissions: [], screen: "", read: 0, write: 0 };
      await flow.step(`${p.key}: /me/access answers its permissions`, page, async () => {
        const me = await api(page, "GET", ME);
        if (me.status !== 200) throw new Error(`/me/access ${me.status}`);
        row.permissions = ((me.body?.response as Record<string, unknown>).permissions ?? []) as Row["permissions"];
        const edit = row.permissions.find((x) => x.name === "access.edit");
        if (isAdmin && edit?.scope !== "everywhere") throw new Error("the admin lacks access.edit everywhere");
        if (!isAdmin && row.permissions.some((x) => x.name.startsWith("access."))) {
          throw new Error("a non-Admin holds an access.* permission");
        }
        return `${row.permissions.length} permissions`;
      });
      await flow.step(`${p.key}: the Access control screen ${isAdmin ? "opens" : "is refused"}`, page, async () => {
        await page.goto(UI);
        await settle(page, 10_000);
        const url = new URL(page.url());
        if (isAdmin) {
          await page.getByRole("heading", { level: 1, name: "Access control" }).waitFor({ timeout: 20_000 });
          row.screen = "opens";
        } else {
          if (url.pathname.startsWith(UI)) throw new Error(`stayed on ${url.pathname}`);
          row.screen = `sent to ${url.pathname}${url.search}`;
        }
        // Only seeded test accounts and the clone's admin are pictured: a real person's name shows in the top bar.
        if (p.seeded || isAdmin) await flow.shot(page, `${p.key}-access-screen`);
        return row.screen;
      });
      await flow.step(`${p.key}: the editor's API ${isAdmin ? "answers" : "refuses"} a read and a write`, page, async () => {
        const read = await api(page, "GET", `${A}/roles/`);
        const write = await api(page, "POST", `${A}/roles/`, {});
        row.read = read.status;
        row.write = write.status;
        row.writeMessage = general(write.body);
        if (isAdmin) {
          if (read.status !== 200) throw new Error(`read ${read.status}`);
          if (write.status !== 400) throw new Error(`an empty create should be a 400, got ${write.status}`);
        } else if (read.status !== 403 || write.status !== 403) {
          throw new Error(`read ${read.status}, write ${write.status}: both should be 403`);
        }
        return `read ${read.status}, write ${write.status} (${row.writeMessage ?? ""})`;
      });
      matrix.push(row);
    }
    writeOut("access/persona-matrix.json", matrix);
  } finally {
    await flow.finish();
  }
});
