// Flow 9: the admin creates a short link on the URL Shortener page, edits its title and long URL, then deletes it.
// Checks the list and the url_shortener table after each write.
import { type Page, expect, test } from "@playwright/test";
import { Flow, apiCall, lit, settle, sql, toast } from "../../lib/flows";

// The "What's new" popup opens over any page once per release; "Got it" dismisses it whenever it gets in the way.
async function dismissWhatsNew(page: Page): Promise<void> {
  await page.addLocatorHandler(page.getByRole("dialog", { name: /what's new/i }), async () => {
    await page.getByRole("button", { name: "Got it" }).click();
  });
}

test("url shortener: create, edit, delete a short link", async ({ browser }) => {
  const flow = new Flow("url-shortener", ["admin"]);
  const run = async (go: boolean, name: string, page: Page, fn: () => Promise<string | void>) =>
    go ? flow.step(name, page, fn) : (flow.skip(name), false);
  const ts = flow.stamp.replace("e2e-flow-", "");
  const short = `e2e${ts}`;
  const title = `${flow.stamp} link`;
  const renamed = `${flow.stamp} link edited`;
  const longUrl = `http://localhost:3100/dashboard?from=${flow.stamp}`;
  const longEdited = `http://localhost:3100/dashboard/leaderboard?from=${flow.stamp}`;
  const row = (page: Page) => page.locator("tbody tr", { hasText: short });
  const linkRow = () => sql(`SELECT title, long_url FROM url_shortener WHERE short_url = ${lit(short)}`)[0];
  try {
    const page = await flow.open(browser, "admin");
    await dismissWhatsNew(page);

    const created = await flow.step("create a short link in the Create Short URL dialog", page, async () => {
      await page.goto("/dashboard/url-shortener");
      await page.getByRole("button", { name: "Create New URL" }).click();
      const dialog = page.getByRole("dialog", { name: "Create Short URL" });
      await dialog.locator("#title").fill(title);
      await dialog.locator("#long_url").fill(longUrl);
      await dialog.locator("#short_url").fill(short);
      const res = await apiCall(page, "POST", /^\/api\/v1\/url-shortener\/create\/$/, () =>
        dialog.getByRole("button", { name: "Create link" }).click(),
      );
      if (res.status >= 300) throw new Error(`create answered ${res.status}`);
      const text = await toast(page, /short url created/i);
      await expect(dialog).toBeHidden();
      return `toast: ${text}`;
    });
    if (created) {
      const r = linkRow();
      flow.check("url_shortener row: title", title, r?.[0]);
      flow.check("url_shortener row: long_url", longUrl, r?.[1]);
    }

    const found = await run(created, "find the link in the list by search", page, async () => {
        await page.getByPlaceholder("Search URLs...").fill(short);
        await row(page).waitFor({ timeout: 20_000 });
        await expect(row(page)).toContainText(title);
      });

    const edited = await run(found, "edit the title and long URL", page, async () => {
        await row(page).getByRole("button", { name: "Edit" }).click();
        const dialog = page.getByRole("dialog", { name: "Edit Short URL" });
        await expect(dialog.locator("#title")).toHaveValue(title, { timeout: 15_000 });
        await dialog.locator("#title").fill(renamed);
        await dialog.locator("#long_url").fill(longEdited);
        const res = await apiCall(page, "PUT", /^\/api\/v1\/url-shortener\/edit\/[^/]+\/$/, () =>
          dialog.getByRole("button", { name: "Save changes" }).click(),
        );
        if (res.status >= 300) throw new Error(`edit answered ${res.status}`);
        const text = await toast(page, /short url updated/i);
        await expect(row(page)).toContainText(renamed, { timeout: 15_000 });
        return `toast: ${text}`;
      });
    if (edited) {
      const r = linkRow();
      flow.check("url_shortener title after edit", renamed, r?.[0]);
      flow.check("url_shortener long_url after edit", longEdited, r?.[1]);
    }

    const deleted = await run(edited, "delete the link and confirm", page, async () => {
        await row(page).getByRole("button", { name: "Delete" }).click();
        const dialog = page.getByRole("dialog", { name: "Delete" });
        const res = await apiCall(page, "DELETE", /^\/api\/v1\/url-shortener\/delete\/[^/]+\/$/, () =>
          dialog.getByRole("button", { name: "Delete" }).click(),
        );
        if (res.status >= 300) throw new Error(`delete answered ${res.status}`);
        return `toast: ${await toast(page, /short url deleted/i)}`;
      });
    if (deleted)
      flow.check(
        "url_shortener row gone",
        "0",
        sql(`SELECT COUNT(*) FROM url_shortener WHERE short_url = ${lit(short)}`)[0]?.[0],
      );
    // The list refetches after the delete; when the table is left empty the API answers Django's 400 "No URL
    // related data available" (crates/links/src/list.rs), and the page must not keep showing the deleted row.
    await run(deleted, "the list no longer shows the deleted link", page, async () => {
      await settle(page, 5000);
      await expect(row(page)).toHaveCount(0, { timeout: 10_000 });
    });
    await run(deleted, "after a reload the list no longer shows the deleted link", page, async () => {
      await page.reload();
      await settle(page, 10_000);
      await expect(page.getByRole("button", { name: "Create New URL" })).toBeVisible();
      await expect(page.getByText("No data to display")).toBeVisible({ timeout: 10_000 });
      await expect(row(page)).toHaveCount(0, { timeout: 10_000 });
    });
  } finally {
    await flow.finish();
  }
  expect.soft(flow.ok).not.toBe(false);
});
