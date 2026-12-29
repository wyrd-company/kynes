import { createHash, randomBytes } from "node:crypto";
import { expect, type Locator, type Page, test } from "@playwright/test";
import { CLIENT, submitRequest } from "./agent";
import { checkView } from "./check";
import { CONTENT, call, comeBack, createTemplate, signedIn, signInAs } from "./session";

const preview = (page: Page) => page.getByRole("button", { name: /^Preview( again)?$/ });
const approve = (page: Page) => page.getByRole("button", { name: "Approve voucher", exact: true });
const maxTokens = (page: Page) => page.getByRole("textbox", { name: /^Most tokens it yields/ });
const grants = [{ name: "merge", value: "example/release", delegable: false }];
const kinds = ["voucher", "token", "template"] as const;
type RequestKind = (typeof kinds)[number];
const approvalLabels = {
  voucher: "Approve voucher",
  token: "Approve and sign token",
  template: "Approve and create",
};
const approvalErrors = {
  voucher: "The voucher was not approved",
  token: "The token was not signed",
  template: "The template was not saved",
};

async function pressDecision(page: Page, kind: RequestKind, action: "approve" | "deny") {
  if (action === "deny") {
    await page.getByRole("button", { name: "Deny request", exact: true }).click();
    await page.getByRole("alertdialog").getByRole("button", { name: "Deny request", exact: true }).click();
  } else {
    if (kind !== "template") await preview(page).click();
    await page.getByRole("button", { name: approvalLabels[kind], exact: true }).click();
  }
}
const templateNameFor = (label: string) => label.toLowerCase().replace(/[^a-z0-9]+/g, "-");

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

async function requestForDraft(page: Page, kind: RequestKind, label: string) {
  if (kind === "voucher") return (await proposed(page, { label, grants, limits: { "max-tokens": 1 } })).id;
  const subject = { kind: "t3-thread", id: "other-operator-request" };
  const body =
    kind === "token"
      ? { kind, label, subject, grants }
      : { ...CONTENT, kind, label, name: templateNameFor(label), "requested-by": subject };
  const response = await submitRequest(page.request, new URL(page.url()).origin, body);
  expect(response.status()).toBe(201);
  return (await response.json()).id as string;
}

async function checked(page: Page, name: string, mask: Locator[] = []) {
  const viewport = page.viewportSize();
  await page.setViewportSize({ width: 390, height: 844 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  if (viewport) await page.setViewportSize(viewport);
  await checkView(page, name, mask);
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
  await expect(page.getByText(/^Whoever holds the voucher can use it from any authenticated client/)).toBeVisible();
  await expect(page.getByRole("textbox", { name: "Value From agent" })).toHaveValue("example/release");
  await expect(page.getByRole("textbox", { name: "Most tokens it yields From agent" })).toHaveValue("5");
  await expect(
    page
      .getByRole("group", { name: "The voucher can be used for From template" })
      .getByRole("radio", { name: "8 hours" }),
  ).toBeChecked();
  await checked(page, "request-voucher-review");
  await page.getByRole("button", { name: "Save as template" }).click();
  await expect(page.getByRole("heading", { name: "Save as template" })).toBeVisible();
  await expect(page.getByText(/From agent|From template/)).toHaveCount(0);
  await page.getByRole("button", { name: "Back to the request" }).click();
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
  await expect(page.getByText(/^Once you approve, the requester can collect the voucher at once/)).toContainText(
    "You can cancel the voucher at any time.",
  );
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
  const cancelled = await call(page, "POST", `/api/vouchers/${answer.voucher.id}/cancel`);
  expect(cancelled.state).toBe("cancelled");
  await page.getByRole("link", { name: "View voucher request" }).click();
  await expect(page.getByText(/only if it has not expired or been cancelled/)).toBeVisible();
  await checked(page, "request-voucher-cancelled-result");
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
  for (const name of ["Operator choice", "The voucher can be used for"]) {
    await expect(page.getByRole("group", { name, exact: true })).toBeVisible();
  }
  await expect(
    page.getByRole("group", { name: "Time to live From template" }).getByRole("radio", { name: "No expiry" }),
  ).toBeChecked();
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
  await checked(page, "request-outcome-voucher-decided-before-approval");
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

      const passive = await requestForDraft(page, kind, label);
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
      await expect(page.getByRole("alert")).toContainText("Another operator has decided this request.");
      await expect(page.getByRole("alert")).toContainText(label);
      await expect(page.getByRole("alert").locator("[data-slot=alert-title]")).toHaveCSS("-webkit-line-clamp", "none");
      await expect(page.getByRole("alert")).toBeFocused();
      await expect(page.getByRole("button", { name: /Deny request|Approve|Preview/ })).toHaveCount(0);
      await checked(page, `request-${kind}-decided-on-return`);

      const active = await requestForDraft(page, kind, label);
      await page.goto(`/requests/${active}`);
      await page.getByRole("button", { name: "Deny request" }).click();
      const confirm = page.getByRole("alertdialog").getByRole("button", { name: "Deny request" });
      await expect(confirm).toBeVisible();
      await decideElsewhere(active);
      await confirm.click();
      await expect(page.getByRole("alert")).toContainText("Another operator has decided this request.");
      await expect(page.getByRole("alert")).toContainText(label);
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

const draftDecisions = ["approve-here", "deny-here", "same-operator", "colleague"] as const;

for (const decision of draftDecisions) {
  for (const changed of [false, true]) {
    const caseName = `${decision}-${changed ? "changed" : "unchanged"}`;
    test(`draft table: ${caseName} for token, voucher and template requests`, async ({ browser, baseURL }) => {
      test.setTimeout(150_000);
      const operator = `matrix-${caseName}`;
      const viewer = await signedIn(browser, baseURL ?? "", operator);
      const colleague =
        decision === "colleague" ? await signedIn(browser, baseURL ?? "", `matrix-peer-${caseName}`) : undefined;
      const other = colleague?.page ?? (await viewer.context.newPage());
      const page = viewer.page;
      const elsewhere = decision === "same-operator" || decision === "colleague";
      const keepDraft = elsewhere && changed;
      try {
        if (decision === "approve-here") await call(page, "POST", "/api/key");
        for (const kind of ["voucher", "token", "template"] as const) {
          const label = `Draft table ${caseName} ${kind}`;
          const id = await requestForDraft(page, kind, label);
          await page.goto(`/requests/${id}`);
          const written = `Half-written ${kind}`;
          const field = page.getByRole("textbox", { name: /^Label/ });
          await expect(field).toHaveValue(label);
          if (changed) await field.fill(written);
          else if (decision === "same-operator") {
            await field.fill(written);
            await field.fill(label);
            if (kind === "template") {
              const lifetime = page.getByRole("group", { name: "Time to live", exact: true });
              await lifetime.getByRole("radio", { name: "1 hour", exact: true }).check();
              await lifetime.getByRole("radio", { name: "8 hours", exact: true }).check();
            } else {
              await page.getByRole("radio", { name: "Until a date", exact: true }).check();
              await page
                .getByRole("radio", { name: kind === "token" ? "No expiry" : "No time limit", exact: true })
                .check();
            }
          }
          await expect(page.getByText("Unsaved changes", { exact: true })).toHaveCount(0);
          const independent = keepDraft && kind !== "template";
          const name = `kept-${kind}`;
          const templateLabel = `Independent ${kind} draft`;
          if (independent) {
            await page.getByRole("button", { name: "Save as template" }).click();
            await page.getByRole("textbox", { name: "Name", exact: true }).fill(name);
            await field.fill(templateLabel);
          }
          if (elsewhere) {
            await other.goto(`/requests/${id}`);
            await call(other, "POST", `/api/requests/${id}/deny`);
            await comeBack(page);
          } else if (decision === "deny-here") {
            await page.getByRole("button", { name: "Deny request" }).click();
            await page.getByRole("alertdialog").getByRole("button", { name: "Deny request" }).click();
          } else {
            if (kind !== "template") await preview(page).click();
            const approveLabel = {
              voucher: "Approve voucher",
              token: "Approve and sign token",
              template: "Approve and create",
            }[kind];
            await page.getByRole("button", { name: approveLabel, exact: true }).click();
          }

          if (independent) {
            await expect(page.getByRole("heading", { name: "Save as template" })).toBeVisible();
            await expect(field).toHaveValue(templateLabel);
            await expect(page.getByRole("button", { name: "Save template", exact: true })).toBeEnabled();
            await page.getByRole("button", { name: "Back to the request" }).click();
          }
          if (colleague) {
            await expect(page.getByRole("alert")).toContainText("Another operator has decided this request.");
            await expect(page.getByRole("alert")).toContainText(label);
          } else if (decision !== "approve-here") {
            await expect(page.getByText(new RegExp(`Denied by ${operator}`))).toBeVisible();
          } else if (kind === "token") {
            await expect(page.getByRole("heading", { name: "Token signed" })).toBeVisible();
          } else if (kind === "voucher") {
            await expect(page.getByRole("heading", { name: "Voucher approved" })).toBeVisible();
          } else {
            await expect(page.getByText(/Saved revision 1 of/)).toBeVisible();
          }
          await expect(page.getByRole("button", { name: /Approve|Deny request|Preview/ })).toHaveCount(0);
          await expect(page.getByRole("heading", { name: "Your draft" })).toHaveCount(keepDraft ? 1 : 0);
          await expect(page.getByText("Unsaved changes", { exact: true })).toHaveCount(keepDraft ? 1 : 0);
          if (keepDraft) await expect(field).toHaveValue(written);
          else await expect(page.getByRole("textbox")).toHaveCount(0);
          await checked(page, `draft-table-${kind}-${caseName}`, [page.getByTestId("signed-token")]);

          if (keepDraft) {
            await page.getByRole("button", { name: "Save as template" }).click();
            const nameField = page.getByRole("textbox", { name: "Name", exact: true });
            if (independent) {
              await expect(nameField).toHaveValue(name);
              await expect(field).toHaveValue(templateLabel);
            } else {
              await expect(field).toHaveValue(written);
              await nameField.fill(name);
            }
            await page.getByRole("button", { name: "Save template", exact: true }).click();
            await expect(page.getByRole("heading", { name: "Save as template" })).toHaveCount(0);
            await expect(page.getByRole("heading", { name: "Your draft" })).toHaveCount(independent ? 1 : 0);
            if (independent) await expect(field).toHaveValue(written);
            const { templates } = await call(page, "GET", "/api/templates");
            const saved = templates.find((template: { name: string }) => template.name === name);
            expect(saved?.label).toBe(independent ? templateLabel : written);
            await call(page, "DELETE", `/api/templates/${saved.id}`);
          }
          if (decision === "approve-here" && kind === "template") {
            const { templates } = await call(page, "GET", "/api/templates");
            const saved = templates.find((template: { name: string }) => template.name === templateNameFor(label));
            expect(saved?.label).toBe(changed ? written : label);
            await call(page, "DELETE", `/api/templates/${saved.id}`);
          }
        }
      } finally {
        await viewer.context.close();
        await colleague?.context.close();
      }
    });
  }
}

test("another operator signing in clears the drafts from all three request kinds", async ({ browser, baseURL }) => {
  const viewer = await signedIn(browser, baseURL ?? "", "request-draft-first-session");
  const page = viewer.page;
  const other = await viewer.context.newPage();
  try {
    for (const kind of ["voucher", "token", "template"] as const) {
      const id = await requestForDraft(page, kind, `Session ${kind}`);
      await page.goto(`/requests/${id}`);
      await page.getByRole("textbox", { name: /^Label/ }).fill(`Before switching ${kind}`);
      if (kind !== "template") {
        await page.getByRole("button", { name: "Save as template" }).click();
        await page.getByRole("textbox", { name: "Name", exact: true }).fill(`private-${kind}`);
      }
      const next = `request-draft-after-${kind}`;
      await signInAs(other, next);
      await expect(page.getByText(`Signed in as ${next}`)).toBeVisible();
      await expect(page.getByRole("textbox", { name: /Name|Label/ })).toHaveCount(0);
    }
  } finally {
    await viewer.context.close();
  }
});

test("a read that finds a pending request clears its earlier conflict and restores its actions", async ({ page }) => {
  await signInAs(page, "request-draft-pending-again");
  const id = await requestForDraft(page, "token", "Pending again");
  await page.goto(`/requests/${id}`);
  const field = page.getByRole("textbox", { name: /^Label/ });
  await field.fill("Still writing");
  const details = new RegExp(`/api/requests/${id}$`);
  await page.route(details, (route) =>
    route.fulfill({ status: 404, json: { code: "not-found", message: "There is no request with that id." } }),
  );
  await page.route(new RegExp(`/api/requests/${id}/deny$`), (route) =>
    route.fulfill({
      status: 409,
      json: { code: "request-already-decided", message: "This request has already been decided." },
    }),
  );
  await page.getByRole("button", { name: "Deny request" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Deny request" }).click();
  await expect(page.getByRole("alert")).toContainText("Pending again");
  await expect(page.getByRole("button", { name: "Deny request" })).toHaveCount(0);
  await page.unroute(details);
  await comeBack(page);
  await expect(page.getByRole("alert").filter({ hasText: "Pending again" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Deny request" })).toBeEnabled();
  await expect(field).toHaveValue("Still writing");
});

for (const kind of kinds) {
  test(`request outcomes: ${kind} keeps the focused pending failure for approval and denial`, async ({ page }) => {
    test.setTimeout(120_000);
    await signInAs(page, `request-failures-${kind}`);
    await call(page, "POST", "/api/key");
    const id = await requestForDraft(page, kind, `Pending ${kind}`);
    await page.goto(`/requests/${id}`);
    const field = page.getByRole("textbox", { name: /^Label/ });
    await field.fill(`Keep these edits to the ${kind}`);
    for (const action of ["approve", "deny"] as const) {
      const endpoint = new RegExp(`/api/requests/${id}/${action}$`);
      for (const status of [422, 503, 0] as const) {
        await page.route(endpoint, (route) =>
          status === 0
            ? route.abort()
            : route.fulfill({
                status,
                json: {
                  code: status === 503 ? "storage-unavailable" : "invalid-request",
                  message: "The decision was refused.",
                },
              }),
        );
        const details = new RegExp(`/api/requests/${id}$`);
        if (status === 0) {
          await page.route(details, (route) => route.fulfill({ status: 503, json: { code: "storage-unavailable" } }));
        }
        await pressDecision(page, kind, action);
        if (status === 0) {
          const check = page.getByRole("button", { name: "Check request again" });
          await expect(check).toBeVisible({ timeout: 12_000 });
          await page.unroute(details);
          await check.click();
        }
        const failure = page.getByRole("alert").filter({
          hasText: action === "approve" ? approvalErrors[kind] : "The request was not denied",
        });
        await expect(failure).toContainText("The request is still pending.");
        await expect(failure).toContainText(
          status === 503 ? "Kynes cannot reach its database" : status === 0 ? "Kynes could not be reached" : "refused",
        );
        await expect(failure).toBeFocused();
        await expect(failure).toBeInViewport();
        await expect(field).toHaveValue(`Keep these edits to the ${kind}`);
        await expect(page.getByRole("heading", { name: "Your draft" })).toHaveCount(0);
        if (action === "approve" && kind !== "template") {
          await expect(page.getByRole("button", { name: approvalLabels[kind], exact: true })).toHaveCount(0);
        }
        await comeBack(page);
        await expect(failure).toBeVisible();
        if (status === 503) await checked(page, `request-outcome-${kind}-${action}-failed-pending`);
        if (action === "deny" && status === 422) {
          const deny = page.getByRole("button", { name: "Deny request", exact: true });
          await deny.click();
          await page.getByRole("alertdialog").getByRole("button", { name: "Cancel" }).click();
          await expect(deny).toBeFocused();
          await expect(failure).toBeVisible();
        }
        await page.unroute(endpoint);
      }
    }
    await pressDecision(page, kind, "deny");
    await expect(page.getByText("Denied", { exact: true })).toBeVisible();
    await expect(page.getByRole("alert").filter({ hasText: "The request was not denied" })).toHaveCount(0);
  });

  test(`request outcomes: ${kind} loses the answer but reads the matching or different decision`, async ({ page }) => {
    test.setTimeout(120_000);
    await signInAs(page, `request-missing-answer-${kind}`);
    await call(page, "POST", "/api/key");
    for (const outcome of ["approve", "deny", "different approval"] as const) {
      const label = `Lost ${outcome} ${kind}`;
      const id = await requestForDraft(page, kind, label);
      await page.goto(`/requests/${id}`);
      await page.getByRole("textbox", { name: /^Label/ }).fill(`Edited ${label}`);
      const details = new RegExp(`/api/requests/${id}$`);
      const action = outcome === "deny" ? "deny" : "approve";
      const endpoint = new RegExp(`/api/requests/${id}/${action}$`);
      await page.route(details, (route) => route.fulfill({ status: 503, json: { code: "storage-unavailable" } }));
      await page.route(endpoint, async (route) => {
        const response =
          outcome === "different approval"
            ? await route.fetch({ postData: { ...route.request().postDataJSON(), label: `Different ${label}` } })
            : await route.fetch();
        expect(response.status()).toBe(action === "deny" ? 200 : 201);
        await route.abort();
      });
      await pressDecision(page, kind, action);
      const uncertain = page.getByRole("alert").filter({ hasText: "Kynes could not confirm the decision." });
      await expect(uncertain).toBeVisible();
      if (outcome === "approve") await checked(page, `request-outcome-${kind}-cannot-confirm`);
      await page.unroute(details);
      await page.unroute(endpoint);
      await uncertain.getByRole("button", { name: "Check request again" }).click();
      await expect(page.getByText(action === "deny" ? "Denied" : "Approved", { exact: true })).toBeVisible();
      await expect(uncertain).toHaveCount(0);
      await expect(page.getByText(approvalErrors[kind], { exact: true })).toHaveCount(0);
      await expect(page.getByRole("heading", { name: "Your draft" })).toHaveCount(
        outcome === "different approval" ? 1 : 0,
      );
      if (outcome === "different approval") {
        await expect(page.getByRole("textbox", { name: /^Label/ })).toHaveValue(`Edited ${label}`);
      }
      if (action === "approve" && kind === "template") {
        const { templates } = await call(page, "GET", "/api/templates");
        const saved = templates.find((template: { name: string }) => template.name === templateNameFor(label));
        await call(page, "DELETE", `/api/templates/${saved.id}`);
      }
    }
  });

  test(`request outcomes: untouched ${kind} survives an unreadable conflict and is pending again`, async ({ page }) => {
    await signInAs(page, `request-pending-again-${kind}`);
    const id = await requestForDraft(page, kind, `Unreadable ${kind}`);
    await page.goto(`/requests/${id}`);
    await expect(page.getByRole("button", { name: "Deny request", exact: true })).toBeEnabled();
    const details = new RegExp(`/api/requests/${id}$`);
    const denial = new RegExp(`/api/requests/${id}/deny$`);
    await page.route(details, (route) => route.fulfill({ status: 503, json: { code: "storage-unavailable" } }));
    await page.route(denial, (route) =>
      route.fulfill({
        status: 409,
        json: { code: "request-already-decided", message: "This request has already been decided." },
      }),
    );
    await pressDecision(page, kind, "deny");
    const conflict = page.getByRole("alert").filter({ hasText: "This request has already been decided." });
    await expect(conflict).toContainText(`Unreadable ${kind}`);
    await expect(conflict).toBeFocused();
    await expect(page.getByRole("heading", { name: "Your draft" })).toHaveCount(0);
    await expect(page.getByRole("textbox", { name: /^Label/ })).toHaveCount(0);
    await expect(page.getByRole("button", { name: "Deny request", exact: true })).toHaveCount(0);
    const retry = conflict.getByRole("button", { name: "Try again" });
    await expect(retry).toBeVisible({ timeout: 12_000 });
    await checked(page, `request-outcome-${kind}-unreadable`);
    await page.unroute(details);
    await page.unroute(denial);
    await retry.click();
    await expect(conflict).toHaveCount(0);
    const failure = page.getByRole("alert").filter({ hasText: "The request was not denied" });
    await expect(failure).toContainText("The request is still pending.");
    await expect(failure).toBeFocused();
    await expect(page.getByRole("button", { name: "Deny request", exact: true })).toBeEnabled();
  });
}

for (const kind of ["token", "voucher"] as const) {
  test(`request outcomes: an independent template survives leaving an untouched ${kind} request decided elsewhere`, async ({
    page,
    browser,
    baseURL,
  }) => {
    await signInAs(page, `template-from-${kind}`);
    const colleague = await signedIn(browser, baseURL ?? "", `template-colleague-${kind}`);
    try {
      const id = await requestForDraft(page, kind, `Untouched ${kind}`);
      await page.goto(`/requests/${id}`);
      await page.getByRole("button", { name: "Save as template" }).click();
      const name = page.getByRole("textbox", { name: "Name", exact: true });
      const label = page.getByRole("textbox", { name: "Label", exact: true });
      await name.fill(`independent-${kind}`);
      await label.fill(`Independent ${kind} terms`);
      await call(colleague.page, "POST", `/api/requests/${id}/deny`);
      await comeBack(page);
      await expect(name).toHaveValue(`independent-${kind}`);
      await page.getByRole("button", { name: "Back to the request" }).click();
      await expect(page.getByRole("alert")).toContainText("Another operator has decided this request.");
      await expect(page.getByRole("heading", { name: "Your draft" })).toHaveCount(0);
      await checked(page, `request-outcome-${kind}-resume-independent-template`);
      await page.getByRole("button", { name: "Save as template" }).click();
      await expect(name).toHaveValue(`independent-${kind}`);
      await expect(label).toHaveValue(`Independent ${kind} terms`);
      await page.getByRole("button", { name: "Save template", exact: true }).click();
      await expect(page.getByRole("heading", { name: "Save as template" })).toHaveCount(0);
      const { templates } = await call(page, "GET", "/api/templates");
      const saved = templates.find((template: { name: string }) => template.name === `independent-${kind}`);
      expect(saved?.label).toBe(`Independent ${kind} terms`);
      await call(page, "DELETE", `/api/templates/${saved.id}`);
    } finally {
      await colleague.context.close();
    }
  });
}

test("request outcomes: a local approval keeps an independently written template", async ({ page }) => {
  await signInAs(page, "request-approved-with-independent-template");
  await call(page, "POST", "/api/key");
  for (const kind of ["token", "voucher"] as const) {
    const id = await requestForDraft(page, kind, `Approve ${kind} here`);
    await page.goto(`/requests/${id}`);
    await page.getByRole("button", { name: "Save as template" }).click();
    const name = page.getByRole("textbox", { name: "Name", exact: true });
    await name.fill(`after-local-${kind}`);
    await page.getByRole("button", { name: "Back to the request" }).click();
    await pressDecision(page, kind, "approve");
    await expect(
      page.getByRole("heading", { name: kind === "token" ? "Token signed" : "Voucher approved" }),
    ).toBeVisible();
    await expect(page.getByRole("heading", { name: "Your draft" })).toHaveCount(0);
    await checked(page, `request-outcome-${kind}-approved-with-independent-template`, [
      page.getByTestId("signed-token"),
    ]);
    await page.getByRole("button", { name: "Save as template" }).click();
    await expect(name).toHaveValue(`after-local-${kind}`);
  }
});

test("request outcomes: returning to the original terms after saving a template leaves no request draft", async ({
  page,
  browser,
  baseURL,
}) => {
  await signInAs(page, "request-saved-then-reverted");
  const colleague = await signedIn(browser, baseURL ?? "", "request-saved-then-reverted-colleague");
  try {
    for (const kind of ["token", "voucher"] as const) {
      const original = `Original ${kind}`;
      const id = await requestForDraft(page, kind, original);
      await page.goto(`/requests/${id}`);
      const field = page.getByRole("textbox", { name: /^Label/ });
      await field.fill(`Save these ${kind} terms`);
      await page.getByRole("button", { name: "Save as template" }).click();
      await page.getByRole("textbox", { name: "Name", exact: true }).fill(`then-revert-${kind}`);
      await page.getByRole("button", { name: "Save template", exact: true }).click();
      await expect(page.getByRole("heading", { name: "Save as template" })).toHaveCount(0);
      await expect(field).toHaveValue(`Save these ${kind} terms`);
      await field.fill(original);
      await call(colleague.page, "POST", `/api/requests/${id}/deny`);
      await comeBack(page);
      await expect(page.getByRole("alert")).toContainText(original);
      await expect(page.getByRole("heading", { name: "Your draft" })).toHaveCount(0);
      await expect(page.getByRole("button", { name: "Save as template" })).toHaveCount(0);
      const { templates } = await call(page, "GET", "/api/templates");
      const saved = templates.find((template: { name: string }) => template.name === `then-revert-${kind}`);
      expect(saved?.label).toBe(`Save these ${kind} terms`);
      await call(page, "DELETE", `/api/templates/${saved.id}`);
    }
  } finally {
    await colleague.context.close();
  }
});

for (const kind of ["token", "voucher"] as const) {
  for (const from of ["request", "new form"] as const) {
    test(`template reopening: ${kind} ${from} keeps the name and scope and saves only the terms shown`, async ({
      page,
      browser,
      baseURL,
    }) => {
      test.setTimeout(90_000);
      const place = from === "request" ? "request" : "new";
      await signInAs(page, `template-reopening-${kind}-${place}`);
      let id = from === "request" ? await requestForDraft(page, kind, "Agent terms") : undefined;
      const start = id ? `/requests/${id}` : kind === "token" ? "/tokens/new" : "/vouchers/new";
      const back = id ? "Back to the request" : kind === "token" ? "Back to the token" : "Back to new voucher";
      const label = page.getByRole("textbox", { name: /^Label/ });
      const name = page.getByRole("textbox", { name: "Name", exact: true });
      const scope = page.getByRole("radio", { name: "Team", exact: true });
      const restore = page.getByRole("button", { name: "Restore earlier template terms", exact: true });
      const open = () => page.getByRole("button", { name: "Save as template", exact: true }).click();
      const backToForm = () => page.getByRole("button", { name: back, exact: true }).click();
      const warning = page
        .getByRole("alert")
        .filter({ hasText: "Newer terms from the form replaced your template edits" });
      const suffix = `${kind}-${place}`;
      const save = async (templateName: string, expectLabel: string) => {
        const response = page.waitForResponse(
          (result) => result.url().endsWith("/api/templates") && result.request().method() === "POST",
        );
        await page.getByRole("button", { name: "Save template", exact: true }).click();
        const created = await response;
        expect(created.status()).toBe(201);
        const { id: templateId } = await created.json();
        await expect(page.getByRole("heading", { name: "Save as template" })).toHaveCount(0);
        expect(await call(page, "GET", `/api/templates/${templateId}`)).toMatchObject({
          name: templateName,
          scope: "team",
          label: expectLabel,
        });
        await call(page, "DELETE", `/api/templates/${templateId}`);
      };

      await page.goto(start);
      await label.fill("First terms from the form");
      await test.step("only name and scope were written in the earlier template", async () => {
        const templateName = `reopened-${suffix}`;
        await open();
        await name.fill(templateName);
        await scope.check();
        await backToForm();
        await label.fill("Newer terms from the form");
        await open();
        await expect(label).toHaveValue("Newer terms from the form");
        await expect(name).toHaveValue(templateName);
        await expect(scope).toBeChecked();
        await expect(restore).toHaveCount(0);
        await save(templateName, "Newer terms from the form");
        await expect(label).toHaveValue("Newer terms from the form");
      });

      if (id) {
        await call(page, "POST", `/api/requests/${id}/deny`);
        await comeBack(page);
        await expect(page.getByText("Denied", { exact: true })).toBeVisible();
        await expect(page.getByRole("heading", { name: "Your draft" })).toHaveCount(0);
        id = await requestForDraft(page, kind, "Agent terms for the restore trial");
        await page.goto(`/requests/${id}`);
        await label.fill("First terms for the restore trial");
      }

      await test.step("independent terms can be restored and saved without marking the newer form saved", async () => {
        const templateName = `restored-${suffix}`;
        await open();
        await name.fill(templateName);
        await scope.check();
        await label.fill("Earlier terms written in the template");
        if (kind === "token") {
          await backToForm();
          await page.getByRole("textbox", { name: "Id", exact: true }).fill("different-subject");
          await open();
          await expect(label).toHaveValue("Earlier terms written in the template");
          await expect(name).toHaveValue(templateName);
          await expect(warning).toHaveCount(0);
        }
        await backToForm();
        await label.fill("Latest terms from the form");
        await open();
        await expect(label).toHaveValue("Latest terms from the form");
        await expect(name).toHaveValue(templateName);
        await expect(scope).toBeChecked();
        await expect(warning).toBeVisible();
        await expect(warning.locator("[data-slot=alert-title]")).toHaveCSS("-webkit-line-clamp", "none");
        await checked(page, `template-reopening-${suffix}-newer-terms`);
        await label.fill("Terms edited since reopening");
        await restore.click();
        await expect(label).toHaveValue("Earlier terms written in the template");
        await expect(name).toHaveValue(templateName);
        await expect(scope).toBeChecked();
        await expect(page.getByRole("alert").filter({ hasText: "Earlier template terms restored" })).toBeFocused();
        await checked(page, `template-reopening-${suffix}-restored-terms`);
        await page.getByRole("button", { name: "Undo restore", exact: true }).click();
        await expect(label).toHaveValue("Terms edited since reopening");
        await expect(page.getByRole("alert").filter({ hasText: "Restore undone" })).toBeFocused();
        await expect(name).toHaveValue(templateName);
        await expect(scope).toBeChecked();
        await checked(page, `template-reopening-${suffix}-undo-restore`);
        await restore.click();
        await expect(label).toHaveValue("Earlier terms written in the template");
        await save(templateName, "Earlier terms written in the template");
        await expect(label).toHaveValue("Latest terms from the form");
      });

      if (id) {
        const colleague = await signedIn(browser, baseURL ?? "", `template-reopening-colleague-${kind}`);
        try {
          await call(colleague.page, "POST", `/api/requests/${id}/deny`);
          await comeBack(page);
          await expect(page.getByRole("heading", { name: "Your draft" })).toBeVisible();
          await expect(label).toHaveValue("Latest terms from the form");
          await expect(page.getByRole("button", { name: "Save as template", exact: true })).toBeEnabled();
          await checked(page, `template-reopening-${suffix}-request-draft`);
        } finally {
          await colleague.context.close();
        }
      }
    });
  }
}

for (const kind of ["token", "voucher"] as const) {
  for (const decision of draftDecisions) {
    test(`template reopening after ${decision} on a ${kind} request uses the latest form`, async ({
      page,
      context,
      browser,
      baseURL,
    }) => {
      const operator = `template-reopen-${kind}-${decision}`;
      await signInAs(page, operator);
      if (decision === "approve-here") await call(page, "POST", "/api/key");
      const id = await requestForDraft(page, kind, "Before the decision");
      await page.goto(`/requests/${id}`);

      const label = page.getByRole("textbox", { name: /^Label/ });
      const name = page.getByRole("textbox", { name: "Name", exact: true });
      const open = () => page.getByRole("button", { name: "Save as template", exact: true }).click();
      await expect(label).toHaveValue("Before the decision");
      await open();
      await name.fill(operator);
      await label.fill("Earlier independent template terms");
      await page.getByRole("button", { name: "Back to the request", exact: true }).click();
      await label.fill("After, the terms I decided on");

      if (decision === "approve-here") {
        await pressDecision(page, kind, "approve");
        await expect(
          page.getByRole("heading", { name: kind === "token" ? "Token signed" : "Voucher approved" }),
        ).toBeVisible();
      } else if (decision === "deny-here") {
        await pressDecision(page, kind, "deny");
        await expect(page.getByText(`Denied by ${operator}`, { exact: false })).toBeVisible();
      } else {
        const colleague =
          decision === "colleague" ? await signedIn(browser, baseURL ?? "", `template-reopen-${kind}-peer`) : undefined;
        const other = colleague?.page ?? (await context.newPage());
        try {
          await other.goto(`/requests/${id}`);
          await call(other, "POST", `/api/requests/${id}/deny`);
          await comeBack(page);
          await expect(page.getByRole("heading", { name: "Your draft" })).toBeVisible();
          await expect(label).toHaveValue("After, the terms I decided on");
        } finally {
          if (colleague) await colleague.context.close();
          else await other.close();
        }
      }

      await checked(page, `template-entry-${kind}-${decision}`, [page.getByTestId("signed-token")]);
      await open();
      await expect(name).toHaveValue(operator);
      await expect(label).toHaveValue("After, the terms I decided on");
      await expect(page.getByRole("button", { name: "Restore earlier template terms", exact: true })).toBeVisible();
      await checked(page, `template-opened-${kind}-${decision}`);
      if (decision === "same-operator") {
        await page.getByRole("button", { name: "Back to the request", exact: true }).click();
        await label.fill("Before the decision");
        await expect(page.getByRole("heading", { name: "Your draft" })).toHaveCount(0);
        await open();
        await expect(name).toHaveValue(operator);
        await expect(label).toHaveValue("Before the decision");
        await checked(page, `template-opened-${kind}-last-form`);
      }
      await page.getByRole("button", { name: "Save template", exact: true }).click();
      await expect(page.getByRole("heading", { name: "Save as template" })).toHaveCount(0);
      const { templates } = await call(page, "GET", "/api/templates");
      const saved = templates.find((entry: { name: string }) => entry.name === operator);
      expect(saved?.label).toBe(decision === "same-operator" ? "Before the decision" : "After, the terms I decided on");
      await call(page, "DELETE", `/api/templates/${saved.id}`);
    });
  }
}

test("template reopening from a decided proposal uses the remaining draft or its last form", async ({
  page,
  context,
}) => {
  await signInAs(page, "template-reopen-proposal");
  const id = await requestForDraft(page, "template", "Original proposal");
  const route = `/requests/${id}`;
  await page.goto(route);
  const label = page.getByRole("textbox", { name: /^Label/ });
  const name = page.getByRole("textbox", { name: "Name", exact: true });
  const open = () => page.getByRole("button", { name: "Save as template", exact: true }).click();
  const back = () => page.getByRole("button", { name: "Back to the request", exact: true }).click();
  await label.fill("First draft terms");
  const other = await context.newPage();
  await other.goto(route);
  await call(other, "POST", `/api/requests/${id}/deny`);
  await comeBack(page);
  await other.close();

  await open();
  await name.fill("proposal-draft");
  await label.fill("Independent template terms");
  await back();
  await label.fill("Newer proposal draft terms");
  await open();
  await expect(label).toHaveValue("Newer proposal draft terms");
  await expect(name).toHaveValue("proposal-draft");
  await checked(page, "template-opened-proposal-draft");

  await back();
  await label.fill("Original proposal");
  await expect(page.getByRole("heading", { name: "Your draft" })).toHaveCount(0);
  await open();
  await expect(label).toHaveValue("Original proposal");
  await expect(name).toHaveValue("proposal-draft");
  await checked(page, "template-opened-proposal-last-form");
});

test("a signed token remains mentioned through a failed read and leaves no draft after another tab stores it", async ({
  page,
  context,
}) => {
  await signInAs(page, "request-draft-signed-and-held");
  await call(page, "POST", "/api/key");
  const id = await requestForDraft(page, "token", "Held token");
  await page.goto(`/requests/${id}`);
  await page.getByRole("textbox", { name: "Label", exact: true }).fill("Edited held token");
  await page.getByRole("button", { name: "Remove grant 1", exact: true }).click();
  await preview(page).click();
  await page.request.get("/dev/storing?works=false");
  try {
    const details = new RegExp(`/api/requests/${id}$`);
    await page.route(details, (route) => route.fulfill({ status: 503, json: { code: "storage-unavailable" } }));
    await page.getByRole("button", { name: "Approve and sign token" }).click();
    await expect(page.getByText("The token is signed but not stored")).toBeVisible();
    await expect(page.getByRole("button", { name: /Preview|Deny request/ })).toHaveCount(0);
    await expect(page.getByRole("button", { name: "Store the token" })).toHaveCount(0);
    await checked(page, "draft-table-token-signed-request-unreadable");
    await page.unroute(details);
    await page.route(details, (route) =>
      route.fulfill({ status: 404, json: { code: "not-found", message: "There is no request with that id." } }),
    );
    const missing = page.waitForResponse(
      (response) => response.url().endsWith(`/api/requests/${id}`) && response.status() === 404,
    );
    await page.getByRole("button", { name: "Try again" }).click();
    await missing;
    await expect(page.getByText("The token is signed but not stored")).toBeVisible();
    await page.unroute(details);
    await page.getByRole("button", { name: "Try again" }).click();
    await expect(page.getByRole("button", { name: "Store the token" })).toBeVisible();
    await expect(page.getByText("The token is signed but not stored")).toBeVisible();
    const other = await context.newPage();
    await other.goto(`/requests/${id}`);
    await other.request.get("/dev/storing?works=true");
    await other.getByRole("button", { name: "Store the token" }).click();
    await expect(other.getByRole("heading", { name: "Token signed" })).toBeVisible();
    await comeBack(page);
    await expect(page.getByText("Approved", { exact: true })).toBeVisible();
    await expect(page.getByText("Edited held token", { exact: true })).toBeVisible();
    await expect(page.getByText("The token is signed but not stored")).toHaveCount(0);
    await expect(page.getByRole("heading", { name: "Your draft" })).toHaveCount(0);
    await expect(page.getByRole("textbox")).toHaveCount(0);
    await other.close();
  } finally {
    await page.request.get("/dev/storing?works=true");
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
    await expect(page.getByRole("alert")).toContainText("Another operator has decided this request.");
    await expect(page.getByRole("alert")).toContainText("Lost answer");
    await expect(page.getByRole("alert")).toBeFocused();
    await expect(page.getByRole("button", { name: /Deny request|Approve|Preview|Check request again/ })).toHaveCount(0);
  } finally {
    await colleague.context.close();
  }
});
