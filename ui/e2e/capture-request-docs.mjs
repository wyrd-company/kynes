// Captures reproducible desktop screenshots of the token-request web UI workflow
// into docs/user/assets/ using synthetic data and the local dev-service.
// Run via `task docs:capture:request`.

import path from "node:path";
import { chromium } from "@playwright/test";
import { submitRequest } from "./agent.ts";
import { assetsDir, startDevService } from "./dev-service.mjs";

const { child, baseUrl } = await startDevService();
const browser = await chromium.launch();
try {
  const context = await browser.newContext({
    viewport: { width: 1280, height: 800 },
    colorScheme: "light",
    reducedMotion: "reduce",
    timezoneId: "America/Los_Angeles",
  });
  const page = await context.newPage();

  // Sign in as boblangley and create a synthetic keypair.
  await page.goto(`${baseUrl}/dev/sign-in?operator=boblangley`);
  await page.getByRole("navigation", { name: "Main" }).getByRole("link", { name: "Key" }).click();
  await page.getByRole("button", { name: "Create keypair" }).click();
  await page.getByTestId("public-key").waitFor();

  // Submit a synthetic token request as an agent does with `kynes request --ttl 24h`.
  const resp = await submitRequest(page.request, baseUrl, {
    label: "Kynes release night",
    subject: { kind: "t3-thread", id: "lead" },
    "operator-choice": { delegable: true },
    grants: [
      { name: "merge", value: "wyrd-company/kynes", delegable: true },
      { name: "release", value: "wyrd-company/kynes", delegable: false },
    ],
    directives: ["Do not merge until CI is green"],
    "lifetime-seconds": 86_400,
  });
  if (resp.status() !== 201) throw new Error(`unexpected status ${resp.status()}`);
  const submitted = await resp.json();

  // 1. Capture the pending Requests list view.
  await page.goto(`${baseUrl}/requests`);
  await page.getByRole("heading", { name: "Kynes release night" }).waitFor();
  await page.waitForTimeout(200);
  await page.screenshot({ path: path.join(assetsDir, "requests-pending.png"), fullPage: true });

  // 2. Capture the Review & Preview view.
  await page.goto(`${baseUrl}/requests/${submitted.id}`);
  await page.getByRole("button", { name: "Preview" }).click();
  await page.getByTestId("preview").waitFor();
  await page.waitForTimeout(200);
  await page.screenshot({ path: path.join(assetsDir, "request-review.png"), fullPage: true });

  // 3. Capture the Token signed result view.
  await page.getByRole("button", { name: "Approve and sign token" }).click();
  await page.getByRole("heading", { level: 1, name: "Token signed" }).waitFor();
  await page.waitForTimeout(200);
  await page.screenshot({ path: path.join(assetsDir, "request-signed.png"), fullPage: true });

  await context.close();
} finally {
  await browser.close();
  child.kill("SIGTERM");
}
