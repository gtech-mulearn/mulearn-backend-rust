// Flow 7: the admin creates a task in Management → Tasks, edits its title in the list's edit dialog, then deletes
// it. Checks what the list shows and what task_list holds after each write (a delete is soft: is_deleted = 1).
import { type Page, expect, test } from "@playwright/test";
import { Flow, apiCall, lit, settle, sql, toast } from "../../lib/flows";

// The "What's new" popup opens over any page once per release; "Got it" dismisses it whenever it gets in the way.
async function dismissWhatsNew(page: Page): Promise<void> {
  await page.addLocatorHandler(page.getByRole("dialog", { name: /what's new/i }), async () => {
    await page.getByRole("button", { name: "Got it" }).click();
  });
}

test("admin tasks: create, edit, delete", async ({ browser }) => {
  const flow = new Flow("admin-tasks", ["admin"]);
  const run = async (go: boolean, name: string, page: Page, fn: () => Promise<string | void>) =>
    go ? flow.step(name, page, fn) : (flow.skip(name), false);
  const ts = flow.stamp.replace("e2e-flow-", "");
  const hashtag = `#e2eflow${ts}`;
  const title = `${flow.stamp} task`;
  const edited = `${flow.stamp} edited`;
  const row = (page: Page) => page.locator("tbody tr", { hasText: hashtag });
  const taskRow = () =>
    sql(`SELECT title, karma, is_deleted, active FROM task_list WHERE hashtag = ${lit(hashtag)}`)[0];
  try {
    const page = await flow.open(browser, "admin");
    await dismissWhatsNew(page);

    const created = await flow.step("create the task in the create form", page, async () => {
      await page.goto("/dashboard/management/tasks/create");
      await page.locator("#hashtag").fill(hashtag);
      await page.locator("#title").fill(title);
      await page.locator("#karma").fill("50");
      await page.locator("#usage_count").fill("1");
      await page.locator("#type_id").click();
      const option = page.getByRole("option").filter({ hasText: /general/i }).first();
      await (((await option.count()) > 0) ? option : page.getByRole("option").first()).click();
      await page.getByPlaceholder("Write task description here...").fill("Made by the e2e write-flow test.");
      const res = await apiCall(page, "POST", /^\/api\/v1\/dashboard\/task\/$/, () =>
        page.getByRole("button", { name: "Create Task" }).click(),
      );
      if (res.status >= 300) throw new Error(`create answered ${res.status}`);
      const text = await toast(page, /task created/i);
      await page.waitForURL(/\/dashboard\/management\/tasks$/, { timeout: 15_000 });
      return `toast: ${text}`;
    });
    if (created) {
      const r = taskRow();
      flow.check("task_list row exists with the title", title, r?.[0]);
      flow.check("task_list karma", "50", r?.[1]);
    }

    const listed = await run(created, "find the task in the tasks list by search", page, async () => {
        await page.goto("/dashboard/management/tasks/list");
        await page.getByPlaceholder("Search tasks...").fill(hashtag);
        await row(page).waitFor({ timeout: 20_000 });
        await expect(row(page)).toContainText(title);
      });

    const editedOk = await run(listed, "edit the title in the edit dialog", page, async () => {
        await row(page).locator("button").first().click();
        const dialog = page.getByRole("dialog", { name: "Edit Task" });
        const input = dialog.locator("#title");
        await expect(input).toHaveValue(title, { timeout: 15_000 });
        await input.fill(edited);
        const res = await apiCall(page, "PUT", /^\/api\/v1\/dashboard\/task\/[^/]+\/$/, () =>
          dialog.getByRole("button", { name: "Save Changes" }).click(),
        );
        if (res.status >= 300) throw new Error(`update answered ${res.status}`);
        const text = await toast(page, /task updated/i);
        await expect(row(page)).toContainText(edited, { timeout: 15_000 });
        return `toast: ${text}`;
      });
    if (editedOk) flow.check("task_list title after edit", edited, taskRow()?.[0]);

    const deleted = await run(editedOk, "delete the task and confirm", page, async () => {
        await row(page).locator("button").nth(1).click();
        const dialog = page.getByRole("alertdialog").or(page.getByRole("dialog", { name: "Delete Task" }));
        const res = await apiCall(page, "DELETE", /^\/api\/v1\/dashboard\/task\/[^/]+\/$/, () =>
          dialog.getByRole("button", { name: "Delete" }).click(),
        );
        if (res.status >= 300) throw new Error(`delete answered ${res.status}`);
        const text = await toast(page, /task deleted/i);
        await settle(page, 5000);
        await expect(row(page)).toHaveCount(0, { timeout: 15_000 });
        return `toast: ${text}`;
      });
    if (deleted) {
      const r = taskRow();
      flow.check("task_list row soft-deleted (is_deleted, active)", "1,0", r ? `${r[2]},${r[3]}` : "no row");
    }
  } finally {
    await flow.finish();
  }
  expect.soft(flow.ok).not.toBe(false);
});
