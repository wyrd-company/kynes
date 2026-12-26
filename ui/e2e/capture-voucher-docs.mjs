// Records the operator voucher workflow against the local development service. The one-time text is masked.

import { execFileSync } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import path from "node:path";
import { chromium } from "@playwright/test";
import { assetsDir, startDevService } from "./dev-service.mjs";

const { child, baseUrl } = await startDevService();
const browser = await chromium.launch();
try {
  const page = await browser.newPage({
    baseURL: baseUrl,
    viewport: { width: 1160, height: 760 },
    colorScheme: "light",
    reducedMotion: "reduce",
    timezoneId: "America/Los_Angeles",
    locale: "en-US",
  });
  const frames = [];
  async function frame(mask = []) {
    frames.push(await page.screenshot({ mask, maskColor: "#535a6e", animations: "disabled" }));
  }
  await page.goto("/dev/sign-in?operator=boblangley");
  const nav = page.getByRole("navigation", { name: "Main" });
  await nav.getByRole("link", { name: "Key" }).click();
  await page.getByRole("button", { name: "Create keypair" }).click();
  await page.getByRole("heading", { name: "Your public key" }).waitFor();
  await page.locator('[data-sonner-toast][data-type="success"]').waitFor({ state: "hidden" });

  await nav.getByRole("link", { name: "Vouchers" }).click();
  await page.getByRole("link", { name: "New voucher" }).click();
  await page.getByLabel("Label", { exact: true }).fill("Evening release");
  const grant = page.getByRole("group", { name: "Grant 1" });
  await grant.getByLabel("Name").fill("merge");
  await grant.getByLabel("Value").fill("example/project");
  await page.getByRole("group", { name: "Time to live" }).getByRole("radio", { name: "1 hour" }).click();
  await page
    .getByRole("group", { name: "The voucher can be used for" })
    .getByRole("radio", { name: "8 hours" })
    .click();
  const count = page.getByLabel("Most tokens it yields");
  await count.fill("3");
  await count.scrollIntoViewIfNeeded();
  await frame();

  await page.getByRole("button", { name: "Preview", exact: true }).click();
  const preview = page.getByRole("heading", { name: "Voucher preview" });
  await preview.waitFor();
  await preview.evaluate((heading) => heading.scrollIntoView({ block: "start", behavior: "instant" }));
  await frame();
  await page.getByRole("button", { name: "Create voucher", exact: true }).click();
  const text = page.getByTestId("voucher-text");
  const voucher = await text.innerText();
  await frame([text]);

  await page.getByRole("link", { name: "View voucher" }).click();
  const open = page.url();
  // These two thread names and the dev-service client are synthetic and work only within this capture.
  for (const id of ["release-coordinator", "release-worker"]) {
    const response = await page.request.post("/api/agent/requests", {
      headers: {
        Authorization: `Basic ${Buffer.from("development:the-development-client-secret-not-a-secret").toString("base64")}`,
      },
      data: {
        kind: "token",
        "pickup-hash": createHash("sha256").update(randomBytes(32)).digest("hex"),
        subject: { kind: "t3-thread", id },
        voucher,
      },
    });
    if (response.status() !== 201) throw new Error(`Test token issuance returned ${response.status()}`);
  }
  await page.goto(open);
  await page.getByText("2 of 3 used").waitFor();
  await page.screenshot({ path: path.join(assetsDir, "voucher-detail.png"), fullPage: true });
  await page.getByText("2 of 3 used").scrollIntoViewIfNeeded();
  await frame();
  await page.getByRole("button", { name: "Cancel voucher", exact: true }).click();
  await page.getByRole("button", { name: "Cancel and revoke" }).waitFor();
  await frame();
  await page.getByRole("button", { name: "Cancel and revoke" }).click();
  await page.getByText("2 tokens are revoked.", { exact: false }).waitFor();
  const result = page.getByRole("status").filter({ hasText: "2 tokens are revoked" });
  await page.waitForFunction((element) => document.activeElement === element, await result.elementHandle());
  await frame();
  execFileSync(
    "ffmpeg",
    [
      "-hide_banner",
      "-loglevel",
      "error",
      "-y",
      "-f",
      "image2pipe",
      "-framerate",
      "1/3",
      "-i",
      "pipe:0",
      "-filter_complex",
      "split[original][colors];[colors]palettegen[palette];[original][palette]paletteuse",
      "-loop",
      "0",
      path.join(assetsDir, "voucher-workflow.gif"),
    ],
    { input: Buffer.concat(frames) },
  );
} finally {
  await browser.close();
  child.kill("SIGTERM");
}
