// Captures reproducible desktop screenshots of the token-request web UI workflow
// into docs/user/assets/ using synthetic data and the local dev-service.
// Run via `task docs:capture:request`.

import { spawn } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "@playwright/test";

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, "../..");
const assetsDir = path.join(repoRoot, "docs/user/assets");
const devServiceBin = path.join(repoRoot, "target/debug/examples/dev-service");

function startDevService() {
  return new Promise((resolve, reject) => {
    const child = spawn(devServiceBin, ["127.0.0.1:0"], {
      stdio: ["ignore", "pipe", "pipe"],
    });
    let buffer = "";
    const onData = (chunk) => {
      buffer += chunk.toString();
      const match = /listening on (http:\/\/[^\s/]+)/.exec(buffer);
      if (match) {
        child.stderr.off("data", onData);
        resolve({ child, baseUrl: match[1] });
      }
    };
    child.stderr.on("data", onData);
    child.on("error", reject);
    child.on("exit", (code) => reject(new Error(`dev-service exited early with ${code}: ${buffer}`)));
  });
}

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

  // Submit a synthetic agent token request via the public endpoint.
  const expiresAt = new Date(Date.now() + 24 * 3_600_000).toISOString().replace(/\.\d{3}Z$/, "Z");
  const resp = await page.request.post(`${baseUrl}/api/public/token-requests`, {
    data: {
      label: "Kynes release night",
      subject: { kind: "t3-thread", id: "lead" },
      "operator-choice": { delegable: true },
      grants: [
        { name: "merge", value: "wyrd-company/kynes", delegable: true },
        { name: "release", value: "wyrd-company/kynes", delegable: false },
      ],
      directives: ["Do not merge until CI is green"],
      "expires-at": expiresAt,
    },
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
