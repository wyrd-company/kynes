import { createHash, randomBytes } from "node:crypto";
import { expect, type Page, test } from "@playwright/test";
import { CLIENT, submitRequest } from "./agent";
import { checkView } from "./check";
import { CONTENT, call, comeBack, createTemplate, signedIn, signInAs } from "./session";

const preview = (page: Page) => page.getByRole("button", { name: /^Preview( again)?$/ });
const approve = (page: Page) => page.getByRole("button", { name: "Approve voucher", exact: true });
const maxTokens = (page: Page) => page.getByRole("textbox", { name: /^Most tokens it yields/ });
const grants = [{ name: "merge", value: "example/release", delegable: false }];

async function proposed(page: Page, terms: object, requester = "release-coordinator") {
  const text = `kynes-voucher.${randomBytes(32).toString("base64url")}`;
  const answer = await submitRequest(page.request, new URL(page.url()).origin, {
    kind: "voucher",
    "voucher-hash": createHash("sha256").update(text).digest("hex"),
    "requested-by": { kind: "t3-thread", id: requester },
    ...terms,
  });
  expect(answer.status()).toBe(201);
  const receipt = await answer.json();
  expect(Object.keys(receipt).sort()).toEqual(["created-at", "id", "review-url", "status"]);
  return { id: receipt.id as string, text };
}

async function checked(page: Page, name: string) {
  const viewport = page.viewportSize();
  await page.setViewportSize({ width: 390, height: 844 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  if (viewport) await page.setViewportSize(viewport);
  await checkView(page, name);
}

test("a voucher request shows the requester and the source of fields, and approves the edited terms", async ({
  page,
}) => {
  test.setTimeout(120_000);
  await signInAs(page, "request-voucher-reviewer");
  await call(page, "POST", "/api/key");
  const requester = `release-coordinator-${"long-id".repeat(20)}`;
  await createTemplate(page, "team-release-voucher", {
    grants: [{ name: "merge", value: null, delegable: true }],
    limits: { "valid-for-seconds": 8 * 3600 },
  });
  const { id, text } = await proposed(
    page,
    { template: "team-release-voucher", grants, limits: { "max-tokens": 5 } },
    requester,
  );
  await proposed(page, { label: "Count-only voucher", grants, limits: { "max-tokens": 1 } });
  await proposed(page, { label: "Duration-only voucher", grants, limits: { "valid-for-seconds": 8 * 3600 } });
  await page.goto("/requests");
  const row = page.getByRole("listitem").filter({ hasText: requester });
  await expect(row).toContainText("Voucher");
  await expect(row).toContainText("At most 5 tokens");
  const countOnly = page.getByRole("listitem").filter({ hasText: "Count-only voucher" });
  await expect(countOnly).toContainText("At most 1 token");
  await expect(countOnly).toContainText("No time limit");
  const durationOnly = page.getByRole("listitem").filter({ hasText: "Duration-only voucher" });
  await expect(durationOnly).toContainText("No count limit");
  await expect(durationOnly).toContainText("Usable for 8 hours from approval");
  await checked(page, "request-voucher-list");
  await row.getByRole("link", { name: "Review" }).click();
  await expect(page.getByRole("heading", { name: "Review voucher request" })).toBeVisible();
  await expect(page.getByText(requester, { exact: true })).toBeVisible();
  await expect(page.getByText("(as stated by the requester)")).toBeVisible();
  await expect(page.getByText(CLIENT, { exact: true })).toBeVisible();
  await expect(page.getByText(/^Whoever holds the voucher can use it from any configured client/)).toBeVisible();
  await expect(page.getByRole("textbox", { name: "Value From agent" })).toHaveValue("example/release");
  await expect(page.getByRole("textbox", { name: "Most tokens it yields From agent" })).toHaveValue("5");
  await expect(
    page
      .getByRole("group", { name: "The voucher can be used for From template" })
      .getByRole("radio", { name: "8 hours" }),
  ).toBeChecked();
  await checked(page, "request-voucher-review");
  await preview(page).click();
  await expect(page.getByRole("heading", { name: "Voucher preview" })).toBeFocused();
  await maxTokens(page).fill("4");
  await expect(page.getByRole("textbox", { name: "Most tokens it yields", exact: true })).toHaveValue("4");
  await expect(page.getByRole("group", { name: "The voucher can be used for From template" })).toBeVisible();
  await page.getByRole("textbox", { name: "Label From template", exact: true }).fill("Edited release");
  await expect(page.getByRole("textbox", { name: "Label", exact: true })).toHaveValue("Edited release");
  await page
    .getByRole("group", { name: "Operator choice From template", exact: true })
    .getByRole("checkbox", { name: "Include the operator choice" })
    .uncheck();
  await expect(page.getByRole("group", { name: "Operator choice", exact: true })).toBeVisible();
  await page
    .getByRole("group", { name: "Time to live From template", exact: true })
    .getByRole("radio", { name: "1 hour", exact: true })
    .check();
  await expect(page.getByRole("group", { name: "Time to live", exact: true })).toBeVisible();
  await page
    .getByRole("group", { name: "The voucher can be used for From template", exact: true })
    .getByRole("radio", { name: "24 hours", exact: true })
    .check();
  await expect(page.getByRole("group", { name: "The voucher can be used for", exact: true })).toBeVisible();
  await expect(approve(page)).toHaveCount(0);
  await preview(page).click();
  await expect(page.getByText("At most 4 tokens", { exact: true })).toBeVisible();
  await expect(
    page
      .locator("section")
      .filter({ has: page.getByRole("heading", { name: "Voucher preview" }) })
      .getByText("Usable for 24 hours from approval", { exact: true }),
  ).toBeVisible();
  await expect(page.getByText(/^Approval lets the requester collect the voucher immediately/)).toBeVisible();
  await checked(page, "request-voucher-preview");
  const decision = page.waitForResponse((response) => response.url().endsWith(`/requests/${id}/approve`));
  await approve(page).click();
  const response = await decision;
  expect(response.status()).toBe(201);
  const answer = await response.json();
  expect(answer.request.approved.limits["max-tokens"]).toBe(4);
  expect(await response.text()).not.toContain(text);
  await expect(page.getByRole("heading", { name: "Voucher approved" })).toBeVisible();
  await expect(page.getByRole("heading", { name: "Edited release", level: 3 })).toBeFocused();
  await expect(page.getByText("Usable for 24 hours from approval", { exact: true })).toBeVisible();
  await expect(page.getByText(/^Usable until /)).toBeVisible();
  await checked(page, "request-voucher-approved");
  await page.getByRole("link", { name: "View voucher" }).click();
  await expect(page.getByText("At most 4 tokens", { exact: true })).toBeVisible();
  await expect(page.getByText("Usable for 24 hours from approval", { exact: true })).toBeVisible();
  await expect(page.getByRole("link", { name: "View voucher request" })).toHaveAttribute("href", `/requests/${id}`);
  await checked(page, "request-voucher-issued");
});

test("a voucher request with no limits requires one and a refusal invalidates the preview", async ({ page }) => {
  test.setTimeout(120_000);
  await signInAs(page, "request-voucher-refusal");
  await call(page, "POST", "/api/key");
  await createTemplate(page, "voucher-without-limits-or-lifetime", {
    "operator-choice": null,
    "lifetime-seconds": null,
    grants,
  });
  const { id } = await proposed(page, { label: "On-call handover", template: "voucher-without-limits-or-lifetime" });
  await page.goto(`/requests/${id}`);
  for (const name of ["Operator choice", "Time to live", "The voucher can be used for"]) {
    await expect(page.getByRole("group", { name, exact: true })).toBeVisible();
  }
  await expect(page.getByText(/^Set at least one limit to approve/)).toBeVisible();
  await expect(maxTokens(page)).toHaveValue("");
  await preview(page).click();
  await expect(page.getByText("Choose a time limit or a maximum number of tokens.")).toBeVisible();
  await expect(approve(page)).toHaveCount(0);
  await checked(page, "request-voucher-missing-limit");
  await maxTokens(page).fill("2");
  await preview(page).click();
  const endpoint = new RegExp(`/api/requests/${id}/approve$`);
  let calls = 0;
  await page.route(endpoint, async (route) => {
    calls += 1;
    await route.fulfill({
      status: 422,
      json: {
        code: "invalid-request",
        field: "limits.max-tokens",
        message: "Check the requested token count.",
      },
    });
  });
  await approve(page).click();
  await expect(page.getByText("Check the requested token count.")).toBeVisible();
  await expect(maxTokens(page)).toBeFocused();
  await expect(approve(page)).toHaveCount(0);
  expect(calls).toBe(1);
  await checked(page, "request-voucher-refused");
  await page.unroute(endpoint);
  await page.getByRole("button", { name: "Deny request" }).click();
  const confirmation = page.getByRole("alertdialog");
  await expect(confirmation.getByRole("button", { name: "Cancel" })).toBeFocused();
  await checked(page, "request-voucher-deny-confirmation");
  await confirmation.getByRole("button", { name: "Deny request" }).click();
  await expect(page.getByRole("heading", { name: "Request denied" })).toBeVisible();
  await expect(page.getByRole("heading", { name: "On-call handover", level: 3 })).toBeFocused();
  await checked(page, "request-voucher-denied");
});

test("a decision made elsewhere is read back without acting on the stale preview", async ({ page }) => {
  await signInAs(page, "request-voucher-race");
  await call(page, "POST", "/api/key");
  const { id } = await proposed(page, {
    label: "Stale release",
    grants,
    limits: { "max-tokens": 1 },
  });
  await page.goto(`/requests/${id}`);
  await preview(page).click();
  await expect(approve(page)).toBeEnabled();
  await call(page, "POST", `/api/requests/${id}/deny`);
  await approve(page).click();
  await expect(page.getByText("This request has already been denied.", { exact: true })).toBeVisible();
  await expect(page.getByRole("heading", { name: "Request denied" })).toBeVisible();
  await expect(page.getByRole("alert")).toBeFocused();
  await expect(approve(page)).toHaveCount(0);
  expect((await call(page, "GET", "/api/vouchers?state=all")).vouchers).toEqual([]);
});

test("decisions by another operator close old voucher, token and template reviews", async ({ browser, baseURL }) => {
  test.setTimeout(120_000);
  const viewer = await signedIn(browser, baseURL ?? "", "request-voucher-stale-viewer");
  const decider = await signedIn(browser, baseURL ?? "", "request-voucher-stale-decider");
  try {
    const page = viewer.page;
    await call(decider.page, "POST", "/api/key");
    for (const kind of ["voucher", "token", "template"] as const) {
      const label = `Stale ${kind} review`;
      async function send() {
        if (kind === "voucher") return (await proposed(page, { label, grants, limits: { "max-tokens": 1 } })).id;
        const subject = { kind: "t3-thread", id: "other-operator-request" };
        const body =
          kind === "token"
            ? { kind, label, subject, grants }
            : { ...CONTENT, kind, label, name: "other-operator-proposal", "requested-by": subject };
        const response = await submitRequest(page.request, baseURL ?? "", body);
        expect(response.status()).toBe(201);
        return (await response.json()).id as string;
      }

      async function decideElsewhere(id: string) {
        if (kind === "voucher") {
          await call(decider.page, "POST", `/api/requests/${id}/approve`, {
            label,
            grants,
            limits: { "max-tokens": 1 },
          });
        } else {
          await call(decider.page, "POST", `/api/requests/${id}/deny`);
        }
      }

      const passive = await send();
      await page.goto(`/requests/${passive}`);
      await expect(page.getByRole("button", { name: "Deny request" })).toBeVisible();
      if (kind === "voucher") {
        await expect(page.getByText("The agent wrote the whole proposal.")).toBeVisible();
        await expect(page.getByText("At most 1 token", { exact: true })).toBeVisible();
        await expect(page.getByText("No time limit", { exact: true }).first()).toBeVisible();
        await checked(page, "request-voucher-without-template");
      }
      await decideElsewhere(passive);
      await comeBack(page);
      await expect(page.getByRole("alert")).toContainText("Request no longer available");
      await expect(page.getByRole("alert").locator("[data-slot=alert-title]")).toHaveCSS("-webkit-line-clamp", "none");
      await expect(page.getByRole("alert")).toBeFocused();
      await expect(page.getByRole("button", { name: /Deny request|Approve|Preview/ })).toHaveCount(0);
      await checked(page, `request-${kind}-no-longer-available`);

      const active = await send();
      await page.goto(`/requests/${active}`);
      await page.getByRole("button", { name: "Deny request" }).click();
      const confirm = page.getByRole("alertdialog").getByRole("button", { name: "Deny request" });
      await expect(confirm).toBeVisible();
      await decideElsewhere(active);
      await confirm.click();
      await expect(page.getByRole("alert")).toContainText("This request has already been decided.");
      await expect(page.getByRole("alert")).toBeFocused();
      await expect(page.getByRole("button", { name: /Deny request|Approve|Preview|Check request again/ })).toHaveCount(
        0,
      );
      await checked(page, `request-${kind}-already-decided`);
    }
  } finally {
    await viewer.context.close();
    await decider.context.close();
  }
});

test("checking again after a lost voucher decision closes the review when the request is gone", async ({
  page,
  browser,
  baseURL,
}) => {
  await signInAs(page, "request-voucher-check-again");
  await call(page, "POST", "/api/key");
  const colleague = await signedIn(browser, baseURL ?? "", "request-voucher-check-again-colleague");
  try {
    const { id } = await proposed(page, { label: "Lost answer", grants, limits: { "max-tokens": 1 } });
    await page.goto(`/requests/${id}`);
    await preview(page).click();
    await expect(approve(page)).toBeEnabled();
    const pattern = new RegExp(`/api/requests/${id}(?:/approve)?$`);
    await page.route(pattern, (route) =>
      route.fulfill({ status: 503, json: { code: "storage-unavailable", message: "Try again." } }),
    );
    await approve(page).click();
    const check = page.getByRole("button", { name: "Check request again" });
    await expect(check).toBeVisible();
    await expect(preview(page)).toBeDisabled();
    await call(colleague.page, "POST", `/api/requests/${id}/deny`);
    await page.unroute(pattern);
    await check.click();
    await expect(page.getByRole("alert")).toContainText("Request no longer available");
    await expect(page.getByRole("alert")).toBeFocused();
    await expect(page.getByRole("button", { name: /Deny request|Approve|Preview|Check request again/ })).toHaveCount(0);
  } finally {
    await colleague.context.close();
  }
});
