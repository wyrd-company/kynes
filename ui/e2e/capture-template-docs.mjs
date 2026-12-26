// Captures reproducible desktop screenshots of templates in the web interface into docs/user/assets/, using synthetic data and the local
// dev-service. Run via `task docs:capture:templates`.

import path from "node:path";
import { chromium } from "@playwright/test";
import { assetsDir, startDevService } from "./dev-service.mjs";

const { child, baseUrl } = await startDevService();
const browser = await chromium.launch();
try {
  const context = await browser.newContext({
    baseURL: baseUrl,
    viewport: { width: 1280, height: 800 },
    colorScheme: "light",
    reducedMotion: "reduce",
    timezoneId: "America/Los_Angeles",
  });
  const page = await context.newPage();
  await page.goto("/dev/sign-in?operator=boblangley");
  const headers = { Origin: baseUrl, "Kynes-Operator": "boblangley" };
  await page.request.post("/api/key", { headers, data: {} });

  const release = {
    label: "Kynes release",
    "operator-choice": { delegable: true },
    grants: [
      { name: "merge", value: "wyrd-company/kynes", delegable: true },
      { name: "release", value: "wyrd-company/kynes", delegable: false },
    ],
    directives: ["Do not merge until CI is green"],
    "lifetime-seconds": 86_400,
  };
  const save = async (url, data) => {
    const answer = await page.request.post(url, { headers, data });
    if (answer.status() !== 201) throw new Error(`${url} answered ${answer.status()}: ${await answer.text()}`);
    return answer.json();
  };
  const { id } = await save("/api/templates", { scope: "team", name: "release", ...release });
  const blank = [release.grants[0], { name: "release", value: null, delegable: false }];
  await save(`/api/templates/${id}/revisions`, { replaces: 1, ...release, grants: blank, "lifetime-seconds": 28_800 });

  // 1. The template with its revisions compared.
  await page.goto(`/templates/${id}`);
  await page.getByRole("heading", { name: "Compare revisions" }).waitFor();
  await page.waitForTimeout(200);
  await page.screenshot({ path: path.join(assetsDir, "template-revisions.png"), fullPage: true });

  // 2. A token started from it.
  await page.getByRole("link", { name: "New token" }).last().click();
  await page.getByText("Filled in from release, revision 2.").waitFor();
  await page.waitForTimeout(200);
  await page.screenshot({ path: path.join(assetsDir, "new-token-from-template.png"), fullPage: true });

  await context.close();
} finally {
  await browser.close();
  child.kill("SIGTERM");
}
