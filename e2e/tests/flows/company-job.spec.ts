// Flow 6: the company persona posts a job through the 4-step stepper (it starts as a draft), publishes it, a
// learner finds it on the job board and applies, and the company sees the applicant. Database: the job row
// (draft, then Active), the application row.
import { type Browser, type Page, expect, test } from "@playwright/test";
import { Flow, apiCall, lit, settle, sql, sqlOne, toast } from "../../lib/flows";
import { personas } from "../../lib/personas";

// sql() talks latin1 by default; muids and names may hold other characters.
const q = (query: string) => sql(`SET NAMES utf8mb4; ${query}`);
const one = (query: string) => sqlOne(`SET NAMES utf8mb4; ${query}`);
const userId = (key: string) => {
  const muid = personas().find((p) => p.key === key)?.muid ?? "";
  return one(`SELECT id FROM user WHERE muid = ${lit(muid)}`) ?? "";
};

// The release-notes dialog ("What's new") opens over any page once per version; close it whenever it shows.
async function open(flow: Flow, browser: Browser, persona: string): Promise<Page> {
  const page = await flow.open(browser, persona);
  await page.addLocatorHandler(page.getByRole("dialog", { name: /what's new/i }), async () => {
    await page.getByRole("button", { name: "Got it" }).click();
  });
  // The page tour (driver.js popover) opens on a page's first visit and covers its controls.
  await page.addLocatorHandler(page.getByRole("button", { name: "Skip tour" }), async () => {
    await page.getByRole("button", { name: "Skip tour" }).click();
  });
  return page;
}

test("company posts a job, a learner applies", async ({ browser }) => {
  const flow = new Flow("company-job", ["company", "learner"]);
  const title = `E2E job ${flow.stamp}`;
  const companyUser = userId("company");
  const learnerUser = userId("learner");
  const companyId = one(`SELECT id FROM company WHERE company_user_id = ${lit(companyUser)} AND deleted_at IS NULL`);
  let jobId = "";
  try {
    const co = await open(flow, browser, "company");

    const created = await flow.step("company fills the 4-step job form and creates the job", co, async () => {
      await co.goto("/dashboard/company/jobs/create");
      await co.getByPlaceholder("e.g. Backend Engineer, Product Designer").fill(title);
      await co.getByRole("combobox").first().click();
      await co.getByRole("option", { name: /Full-Time/ }).click();
      await co.getByPlaceholder("e.g. Kochi, Bangalore, Anywhere").fill("Kochi");
      await co.getByPlaceholder(/12-18 LPA/).fill("10-12 LPA");
      await co.getByRole("button", { name: "Next" }).click();
      await co.getByPlaceholder("e.g. Fresher, 2-4 years").fill("Fresher");
      await co
        .getByPlaceholder(/Describe the role, responsibilities/)
        .fill("An end-to-end test posting. Build and test web features with the team.");
      await co.getByRole("button", { name: "Next" }).click();
      await co.getByRole("button", { name: "Next" }).click();
      const res = await apiCall(co, "POST", /\/api\/v1\/dashboard\/company\/jobs\/$/, () =>
        co.getByRole("button", { name: "Create Job" }).click(),
      );
      if (res.status >= 400) throw new Error(`create job answered ${res.status}: ${JSON.stringify(res.body).slice(0, 300)}`);
      await co.waitForURL(/\/dashboard\/company\/jobs\/[0-9a-f-]{36}$/, { timeout: 20_000 });
      jobId = new URL(co.url()).pathname.split("/").pop() ?? "";
      await co.getByRole("heading", { name: title }).waitFor();
      await flow.shot(co, "job-created");
      return `job ${jobId}`;
    });
    if (created) {
      const row = q(`SELECT company_id, status, title, job_type, salary_range FROM company_jobs WHERE id = ${lit(jobId)}`)[0];
      flow.check("job row belongs to the company", companyId, row?.[0]);
      flow.check("new job of the owner is a draft", "Draft", row?.[1]);
      flow.check("job title and type stored", `${title}|Full-Time|10-12 LPA`, row ? `${row[2]}|${row[3]}|${row[4]}` : undefined);
    }

    const published =
      created &&
      (await flow.step("company publishes the draft", co, async () => {
        const res = await apiCall(co, "PATCH", new RegExp(`/company/jobs/${jobId}/$`), () =>
          co.getByRole("button", { name: "Publish Job" }).click(),
        );
        if (res.status >= 400) throw new Error(`publish answered ${res.status}: ${JSON.stringify(res.body).slice(0, 300)}`);
        await co.getByRole("button", { name: "Close Job" }).waitFor({ timeout: 15_000 });
        return (await toast(co, /./, 5000).catch(() => "")) || undefined;
      }));
    if (!created) flow.skip("company publishes the draft");
    if (published) {
      flow.check("job status after publish", "Active", one(`SELECT status FROM company_jobs WHERE id = ${lit(jobId)}`));
    }

    const ln = await open(flow, browser, "learner");
    const found =
      published &&
      (await flow.step("learner finds the job on the job board", ln, async () => {
        await ln.goto("/dashboard/jobs");
        await settle(ln);
        await ln.locator("#jobs-search").fill(flow.stamp);
        await ln.getByText(title).first().waitFor({ timeout: 20_000 });
        await flow.shot(ln, "learner-job-board");
      }));
    if (!published) flow.skip("learner finds the job on the job board");

    const applied =
      found &&
      (await flow.step("learner applies with a resume link", ln, async () => {
        await ln.getByText(title).first().click();
        await ln.locator("#modal-resume-link").fill("https://example.org/e2e-resume.pdf");
        await ln.locator("#modal-cover-note").fill(`Applying from ${flow.stamp}`);
        const res = await apiCall(ln, "POST", new RegExp(`/company/jobs/${jobId}/(apply|applications)/$`), () =>
          ln.getByRole("button", { name: "Apply Now" }).click(),
        );
        if (res.status >= 400) throw new Error(`apply answered ${res.status}: ${JSON.stringify(res.body).slice(0, 300)}`);
        await flow.shot(ln, "learner-applied");
        return (await toast(ln, /./, 5000).catch(() => "")) || undefined;
      }));
    if (!found) flow.skip("learner applies with a resume link");
    if (applied) {
      // Rust writes applications to user_job_application (crates/companies/src/applications/apply.rs:106).
      const app = q(
        `SELECT status, cover_letter, resume_link FROM user_job_application WHERE job_id = ${lit(jobId)} AND user_id = ${lit(learnerUser)}`,
      );
      flow.check("one application row for the learner", 1, app.length);
      flow.check("application is Pending", "Pending", app[0]?.[0]);
      flow.check(
        "cover letter and resume link stored",
        `Applying from ${flow.stamp}|https://example.org/e2e-resume.pdf`,
        app[0] ? `${app[0][1]}|${app[0][2]}` : undefined,
      );
    }

    if (applied) {
      await flow.step("company sees the applicant on the job page", co, async () => {
        const name = one(`SELECT full_name FROM user WHERE id = ${lit(learnerUser)}`) ?? "";
        await co.goto(`/dashboard/company/jobs/${jobId}`);
        await settle(co);
        await co.getByText(name).first().waitFor({ timeout: 20_000 });
        await flow.shot(co, "company-applicants");
      });
    } else flow.skip("company sees the applicant on the job page");
  } finally {
    await flow.finish();
  }
  expect.soft(flow.ok).not.toBe(false);
});
