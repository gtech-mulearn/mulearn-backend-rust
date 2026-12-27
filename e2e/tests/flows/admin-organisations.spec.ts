// Flow 8: the admin adds a college in Management → Organizations (name, code, country, state, district,
// affiliation), renames it in the edit dialog, then deletes it. Checks the list and the organization table.
import { type Page, expect, test } from "@playwright/test";
import { Flow, apiCall, lit, settle, sql, toast } from "../../lib/flows";

// The "What's new" popup opens over any page once per release; "Got it" dismisses it whenever it gets in the way.
async function dismissWhatsNew(page: Page): Promise<void> {
  await page.addLocatorHandler(page.getByRole("dialog", { name: /what's new/i }), async () => {
    await page.getByRole("button", { name: "Got it" }).click();
  });
}

/** Opens a Radix select by its trigger id and picks the option matching `name` (or the first one). */
async function pick(page: Page, triggerId: string, name?: RegExp): Promise<string> {
  const trigger = page.locator(`#${triggerId}`);
  await expect(trigger).toBeEnabled({ timeout: 20_000 });
  await trigger.click();
  const options = page.getByRole("option");
  await options.first().waitFor({ timeout: 20_000 });
  const option = name ? options.filter({ hasText: name }).first() : options.first();
  const label = (await option.innerText()).trim();
  await option.click();
  return label;
}

test("admin organisations: create, edit, delete a college", async ({ browser }) => {
  const flow = new Flow("admin-organisations", ["admin"]);
  const run = async (go: boolean, name: string, page: Page, fn: () => Promise<string | void>) =>
    go ? flow.step(name, page, fn) : (flow.skip(name), false);
  const ts = flow.stamp.replace("e2e-flow-", "");
  const code = `E2E${ts.slice(-8)}`; // organization.code is varchar(12)
  const title = `${flow.stamp} college`;
  const renamed = `${flow.stamp} renamed`;
  const row = (page: Page) => page.locator("tbody tr", { hasText: code });
  const orgRow = () =>
    sql(
      `SELECT o.title, o.org_type, o.district_id IS NOT NULL, o.affiliation_id IS NOT NULL FROM organization o WHERE o.code = ${lit(code)}`,
    )[0];
  const search = async (page: Page) => {
    await page.getByPlaceholder("Search colleges…").fill(code);
    await row(page).waitFor({ timeout: 20_000 });
  };
  try {
    const page = await flow.open(browser, "admin");
    await dismissWhatsNew(page);

    const created = await flow.step("add a college through the Add College dialog", page, async () => {
      await page.goto("/dashboard/management/organizations/list");
      await page.getByRole("button", { name: "Add College" }).click();
      const dialog = page.getByRole("dialog", { name: "Add College" });
      await dialog.locator("#org-title").fill(title);
      await dialog.locator("#org-code").fill(code);
      const country = await pick(page, "org-country", /india/i);
      const state = await pick(page, "org-state", /kerala/i);
      const district = await pick(page, "org-district");
      const affiliation = await pick(page, "org-affiliation");
      const res = await apiCall(page, "POST", /\/organisation\/institutes\/create\/$/, () =>
        dialog.getByRole("button", { name: "Create Organization" }).click(),
      );
      if (res.status >= 300) throw new Error(`create answered ${res.status}`);
      const text = await toast(page, /organization created/i);
      await expect(dialog).toBeHidden();
      return `picked ${country} / ${state} / ${district} / ${affiliation}; toast: ${text}`;
    });
    if (created) {
      const r = orgRow();
      flow.check("organization row: title", title, r?.[0]);
      flow.check("organization row: org_type, district set, affiliation set", "College,1,1", r?.slice(1).join(","));
    }

    const found = await run(created, "find the college in the list by its code", page, async () => {
        await search(page);
        await expect(row(page)).toContainText(title);
      });

    const edited = await run(found, "rename the college in the edit dialog", page, async () => {
        await row(page).getByRole("button", { name: "Edit" }).click();
        const dialog = page.getByRole("dialog", { name: /edit college/i });
        await expect(dialog.locator("#org-title")).toHaveValue(title, { timeout: 15_000 });
        await dialog.locator("#org-title").fill(renamed);
        const res = await apiCall(page, "PUT", /\/organisation\/institutes\/edit\/[^/]+\/$/, () =>
          dialog.getByRole("button", { name: "Save Changes" }).click(),
        );
        if (res.status >= 300) throw new Error(`edit answered ${res.status}`);
        const text = await toast(page, /organization updated/i);
        await expect(row(page)).toContainText(renamed, { timeout: 15_000 });
        return `toast: ${text}`;
      });
    if (edited) flow.check("organization title after edit", renamed, orgRow()?.[0]);

    const deleted = await run(edited, "delete the college and confirm", page, async () => {
        await row(page).getByRole("button", { name: "Delete" }).click();
        const dialog = page.getByRole("dialog", { name: "Delete College" });
        const res = await apiCall(page, "DELETE", /\/organisation\/institutes\/delete\/[^/]+\/$/, () =>
          dialog.getByRole("button", { name: "Delete" }).click(),
        );
        if (res.status >= 300) throw new Error(`delete answered ${res.status}`);
        const text = await toast(page, /organization deleted/i);
        await settle(page, 5000);
        await expect(row(page)).toHaveCount(0, { timeout: 15_000 });
        return `toast: ${text}`;
      });
    if (deleted)
      flow.check("organization row gone", "0", sql(`SELECT COUNT(*) FROM organization WHERE code = ${lit(code)}`)[0]?.[0]);
  } finally {
    await flow.finish();
  }
  expect.soft(flow.ok).not.toBe(false);
});
