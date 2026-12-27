// Flow 10: the admin searches Manage Users for an ordinary dev-clone user (no roles, not an admin, not one of the
// run's personas), changes the user's full name in the edit dialog and saves, then puts the old name back the same
// way. Checks the list and user.full_name after each save.
import { type Page, expect, test } from "@playwright/test";
import { Flow, apiCall, lit, sql, toast } from "../../lib/flows";
import { personas } from "../../lib/personas";

// The "What's new" popup opens over any page once per release; "Got it" dismisses it whenever it gets in the way.
async function dismissWhatsNew(page: Page): Promise<void> {
  await page.addLocatorHandler(page.getByRole("dialog", { name: /what's new/i }), async () => {
    await page.getByRole("button", { name: "Got it" }).click();
  });
}

/** An active user with no role, not an admin and not a persona of this run: id, muid, full name. */
function plainUser(): string[] | undefined {
  const taken = personas()
    .map((p) => p.muid)
    .filter((m): m is string => !!m)
    .map(lit)
    .join(",");
  return sql(
    `SELECT u.id, u.muid, u.full_name FROM user u
      WHERE u.admin = 0 AND u.deleted_at IS NULL AND u.suspended_at IS NULL AND u.muid <> 'system@mulearn'
        AND u.muid NOT IN (${taken})
        AND NOT EXISTS (SELECT 1 FROM user_role_link r WHERE r.user_id = u.id)
        AND u.full_name REGEXP '^[A-Za-z ]{3,60}$'
      ORDER BY u.created_at, u.id LIMIT 1 OFFSET 3`,
  )[0];
}

test("admin users: search a user, edit the full name, save, restore", async ({ browser }) => {
  const flow = new Flow("admin-users", ["admin"]);
  const run = async (go: boolean, name: string, page: Page, fn: () => Promise<string | void>) =>
    go ? flow.step(name, page, fn) : (flow.skip(name), false);
  const target = plainUser();
  if (!target) throw new Error("no plain user found in mu_test_e2e_ui");
  const [id, muid, original] = target;
  const changed = `${original} E2E`;
  flow.note("target: an active dev-clone user with no roles, not an admin, not a persona of this run");
  const fullName = () => sql(`SELECT full_name FROM user WHERE id = ${lit(id)}`)[0]?.[0];
  const row = (page: Page) => page.locator("tbody tr", { hasText: muid });

  /** Opens the user's edit dialog from the list, sets the full name, saves with Done. */
  const saveName = async (page: Page, from: string, to: string): Promise<string> => {
    await row(page).getByRole("button", { name: "Edit" }).click();
    const dialog = page.getByRole("dialog", { name: "Edit User" });
    const input = dialog.locator('input[name="full_name"]');
    await expect(input).toHaveValue(from, { timeout: 20_000 });
    await input.fill(to);
    const res = await apiCall(page, "PATCH", /^\/api\/v1\/dashboard\/user\/[^/]+\/$/, () =>
      dialog.getByRole("button", { name: "Save user details" }).click(),
    );
    if (res.status >= 300) throw new Error(`update answered ${res.status}: ${JSON.stringify(res.body).slice(0, 300)}`);
    const text = await toast(page, /user updated/i);
    await expect(dialog).toBeHidden({ timeout: 15_000 });
    await expect(row(page)).toContainText(to, { timeout: 15_000 });
    return `toast: ${text}`;
  };

  try {
    const page = await flow.open(browser, "admin");
    await dismissWhatsNew(page);

    const found = await flow.step("search the user by muid in Manage Users", page, async () => {
      await page.goto("/dashboard/management/manage-users");
      await page.getByPlaceholder("Search by name, email, Mu ID...").fill(muid);
      await row(page).waitFor({ timeout: 20_000 });
      await expect(row(page)).toContainText(original);
      await expect(page.locator("tbody tr")).toHaveCount(1);
    });

    const saved = await run(found, "edit the full name and save", page, () => saveName(page, original, changed));
    if (saved) flow.check("user.full_name after the edit", changed, fullName());

    const restored = await run(saved, "put the old full name back the same way", page, () =>
      saveName(page, changed, original),
    );
    if (restored) flow.check("user.full_name restored", original, fullName());
    flow.note(restored ? "restored through the UI" : "NOT restored through the UI");
  } finally {
    await flow.finish();
  }
  expect.soft(flow.ok).not.toBe(false);
});
