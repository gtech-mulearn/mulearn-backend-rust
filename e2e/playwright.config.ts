// Browser runs of the dashboard against mulearn-rs (scripts/e2e_stack.sh): the dashboard on E2E_FRONT, its API
// base the gateway on E2E_API. Logins are made once per persona in global-setup.ts.
import { defineConfig } from "@playwright/test";

export const FRONT = process.env.E2E_FRONT ?? "http://localhost:3100";
export const API = process.env.E2E_API ?? "http://127.0.0.1:8080";

export default defineConfig({
  testDir: "tests",
  outputDir: "test-results",
  globalSetup: "./global-setup.ts",
  timeout: 90 * 60_000,
  workers: Number(process.env.E2E_WORKERS ?? 4),
  fullyParallel: true,
  reporter: [["list"], ["json", { outputFile: "out/playwright.json" }]],
  use: {
    baseURL: FRONT,
    headless: true,
    viewport: { width: 1366, height: 860 },
    actionTimeout: 20_000,
    navigationTimeout: 45_000,
    trace: "retain-on-failure",
  },
});
