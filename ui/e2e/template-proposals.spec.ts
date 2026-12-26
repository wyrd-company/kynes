import { expect, type Page, test } from "@playwright/test";
import { submitRequest } from "./agent";
import { checkView } from "./check";
import { CONTENT, call, createTemplate, hold, revise, signedIn } from "./session";

const section = (page: Page, heading: string) =>
  page.locator("section").filter({ has: page.getByRole("heading", { name: heading, exact: true }) });

async function chooseDestination(page: Page, name: string) {
  await page.getByRole("combobox", { name: "Destination" }).click();
  await page.getByRole("option", { name, exact: true }).click();
}

const proposal = {
  ...CONTENT,
  kind: "template",
  "requested-by": { kind: "t3-thread", id: "proposing-thread" },
};

test("reviews an agent's revision against the current one and holds the editor while approval is pending", async ({
  browser,
  baseURL,
}) => {
  test.setTimeout(90_000);
  const { context, page } = await signedIn(browser, baseURL ?? "", "reviewer");
  const coworker = await signedIn(browser, baseURL ?? "", "revision-colleague");
  const id = await createTemplate(page, "proposal-team");
  const sent = await submitRequest(page.request, baseURL ?? "", {
    ...proposal,
    revises: id,
    replaces: 1,
    directives: ["Do not merge until CI is green", "Publish the change log."],
  });
  expect(sent.status()).toBe(201);
  const request = (await sent.json()).id;
  await revise(coworker.page, id, 1, {
    label: "Changed before review",
    directives: [...CONTENT.directives, "Reviewers must check backups."],
  });
  await page.goto("/requests");
  const row = page.getByRole("listitem").filter({ hasText: "proposing-thread" });
  await expect(row.getByText("Revision of proposal-team", { exact: true })).toBeVisible();
  await checkView(page, "proposal-in-requests");
  await row.getByRole("link", { name: "Review" }).click();
  const title = page.getByRole("heading", { name: "Revision proposal for proposal-team" });
  await expect(title).toBeVisible();
  await expect(page.getByRole("alert").filter({ hasText: "The agent did not see revision 2" })).toBeVisible();
  const fromAgent = section(page, "What the agent proposed for proposal-team");
  await expect(fromAgent.getByText("Publish the change log.", { exact: true })).toBeVisible();
  await expect(fromAgent.getByText("Reviewers must check backups.")).toHaveCount(0);
  const approve = page.getByRole("button", { name: "Approve revision" });
  const keep = page.getByRole("button", { name: "Keep these terms and accept the losses" });
  const label = page.getByLabel("Label", { exact: true });
  const losses = page.getByRole("region", { name: "Changes approval would undo" });
  const lostBackup = losses.getByText(
    'Approving removes "Reviewers must check backups.", which revision-colleague added in revision 2.',
    { exact: true },
  );
  await expect(approve).toBeDisabled();
  await keep.scrollIntoViewIfNeeded();
  await expect(lostBackup).toBeVisible();
  await checkView(page, "proposal-review");

  await page.getByRole("button", { name: "Load revision 2 into the editor" }).click();
  await expect(label).toHaveValue("Changed before review");
  await expect(page.getByRole("textbox", { name: "Text" }).last()).toHaveValue("Reviewers must check backups.");
  await expect(fromAgent.getByText("Publish the change log.", { exact: true })).toBeVisible();
  await expect(
    page.getByText(
      "Revision 2 replaced the terms in the editor. Apply the changes you want from the agent’s proposal above, then approve.",
      { exact: true },
    ),
  ).toBeVisible();
  await expect(losses).toHaveCount(0);
  await page.getByRole("button", { name: "Add directive" }).click();
  await page.getByRole("textbox", { name: "Text" }).last().fill("My addition to their revision.");
  await expect(approve).toBeEnabled();
  await expect(keep).toHaveCount(0);
  await checkView(page, "proposal-loaded-revision");
  await page.getByRole("button", { name: "Undo loading revision 2" }).click();
  await expect(label).toHaveValue(proposal.label);
  await expect(page.getByRole("textbox", { name: "Text" }).last()).toHaveValue("Publish the change log.");
  await expect(approve).toBeDisabled();

  await keep.click();
  await expect(approve).toBeEnabled();
  await expect(lostBackup).toBeInViewport();
  await expect(approve).toBeInViewport();
  await label.fill("Approved release");
  await expect(
    section(page, "Changes to proposal-team, revision 2").getByText("Approved release", { exact: true }),
  ).toBeVisible();
  await expect(approve).toBeDisabled();
  await keep.click();

  await revise(page, id, 2, {
    label: "Changed while reviewing",
    directives: [...CONTENT.directives, "Reviewers must check backups.", "Keep the maintenance window."],
  });
  const approvalRoute = new RegExp(`/api/requests/${request}/approve$`);
  const release = await hold(page, approvalRoute);
  await approve.click();
  await expect(page.getByRole("button", { name: "Saving…" })).toBeDisabled();
  await expect(page.getByLabel("Destination")).toBeDisabled();
  await expect(label).toBeDisabled();
  await expect(page.getByRole("button", { name: "Deny request" })).toBeDisabled();
  await release();

  const warning = page.getByRole("alert").filter({ hasText: "Approval was not saved" });
  const lostWindow = losses.getByText(
    'Approving removes "Keep the maintenance window.", which reviewer added in revision 3.',
    { exact: true },
  );
  await expect(warning).toBeFocused();
  await expect(warning).toBeInViewport();
  await expect(approve).toBeInViewport();
  await expect(approve).toBeDisabled();
  await expect(lostBackup).toBeVisible();
  await expect(lostWindow).toBeVisible();
  await expect(label).toHaveValue("Approved release");
  expect((await call(page, "GET", `/api/requests/${request}`)).status).toBe("pending");
  await checkView(page, "proposal-stale-revision");

  await page.setViewportSize({ width: 390, height: 844 });
  await page.getByRole("button", { name: "Load revision 3 into the editor" }).click();
  await expect(label).toHaveValue("Changed while reviewing");
  await expect(warning).toContainText(
    "Revision 3 replaced the terms in the editor. Apply the changes you want from the agent’s proposal above, then approve.",
  );
  await expect(warning).not.toContainText("Your terms keep its changes.");
  await expect(approve).toBeDisabled();
  await page.getByRole("button", { name: "Undo loading revision 3" }).click();
  await keep.click();
  await expect(warning).toBeFocused();
  await expect(lostWindow).toBeInViewport();
  await expect(approve).toBeInViewport();
  await checkView(page, "proposal-loss-accepted");

  // Another refusal requires a fresh acknowledgment, with the warning and approval both in view.
  await revise(coworker.page, id, 3, { label: "One more change" });
  await approve.click();
  await expect(warning).toBeFocused();
  await expect(warning).toBeInViewport();
  await expect(approve).toBeInViewport();
  await expect(approve).toBeDisabled();
  await keep.click();
  await expect(
    losses.getByText(
      'Approving sets the label to "Approved release", replacing "One more change" that revision-colleague set in revision 4.',
      { exact: true },
    ),
  ).toBeInViewport();
  await expect(approve).toBeInViewport();
  await approve.click();

  await expect(page.getByRole("heading", { name: "Approved terms" })).toBeVisible();
  await expect(title).toBeVisible();
  await expect(page.getByText(/Saved revision 5 of/)).toBeVisible();
  await expect(section(page, "Approved terms").getByText("Approved release", { exact: true })).toBeVisible();
  expect((await call(page, "GET", `/api/templates/${id}`)).label).toBe("Approved release");
  await expect(page.getByRole("link", { name: "proposal-team" })).toHaveAttribute("href", `/templates/${id}`);
  await checkView(page, "proposal-approved-team");
  await call(page, "DELETE", `/api/templates/${id}`);
  await coworker.context.close();
  await context.close();
});

test("a failed revision approval keeps the loss review and its acceptance available", async ({ browser, baseURL }) => {
  const operator = await signedIn(browser, baseURL ?? "", "failure-loss-reviewer");
  const colleague = await signedIn(browser, baseURL ?? "", "failure-loss-colleague");
  const { page } = operator;
  try {
    const id = await createTemplate(page, "failure-with-losses");
    const sent = await submitRequest(page.request, baseURL ?? "", {
      ...proposal,
      revises: id,
      replaces: 1,
      directives: [...CONTENT.directives, "Publish the change log."],
    });
    expect(sent.status()).toBe(201);
    const { id: request } = await sent.json();
    await revise(colleague.page, id, 1, {
      directives: [...CONTENT.directives, "Keep the backup."],
      "lifetime-seconds": 7200,
    });
    await page.goto(`/requests/${request}`);
    const approve = page.getByRole("button", { name: "Approve revision", exact: true });
    const accept = page.getByRole("button", { name: "Keep these terms and accept the losses", exact: true });
    const review = page.getByRole("region", { name: "Changes approval would undo" });
    const failure = page.getByRole("alert").filter({ hasText: "The template was not saved" });
    const endpoint = new RegExp(`/api/requests/${request}/approve$`);
    await expect(approve).toBeDisabled();
    await accept.click();
    await page.route(endpoint, (route) => route.fulfill({ status: 503, json: { code: "storage-unavailable" } }));
    await approve.click();
    await expect(failure).toBeFocused();
    await expect(failure).toContainText("The request is still pending.");
    await expect(review).toContainText("Keep the backup");
    await expect(page.getByText("You chose to keep these terms.", { exact: false })).toBeVisible();

    await page
      .getByRole("radiogroup", { name: "Time to live" })
      .getByRole("radio", { name: "1 hour", exact: true })
      .check();
    await expect(approve).toBeDisabled();
    await expect(failure).toBeVisible();
    await expect(review).toContainText("Keep the backup");
    await expect(accept).toBeEnabled();
    await checkView(page, "proposal-failure-and-loss-review");

    await page.getByRole("button", { name: "Load revision 2 into the editor" }).click();
    await expect(failure).toBeVisible();
    await page.getByRole("button", { name: "Undo loading revision 2" }).click();
    await expect(accept).toBeEnabled();
    await expect(failure).toBeVisible();
    await accept.click();
    await page.unroute(endpoint);
    await approve.click();
    await expect(page.getByText(/Saved revision 3 of/)).toBeVisible();
    await expect(failure).toHaveCount(0);
    expect(await call(page, "GET", `/api/templates/${id}`)).toMatchObject({ "lifetime-seconds": 3600 });
    await call(page, "DELETE", `/api/templates/${id}`);
  } finally {
    await colleague.context.close();
    await operator.context.close();
  }
});

test("each loss sentence says what approval does and what the colleague did", async ({ browser, baseURL }) => {
  const operator = await signedIn(browser, baseURL ?? "", "wording-reviewer");
  const coworker = await signedIn(browser, baseURL ?? "", "bob");
  const { page } = operator;
  const first = {
    label: "Release",
    "operator-choice": { delegable: false },
    grants: [
      { name: "merge", value: "example/release", delegable: false },
      { name: "release", value: null, delegable: true },
    ],
    directives: ["Notify release owners.", "Run checks.", "Review logs."],
    "lifetime-seconds": 28_800,
    limits: { "valid-for-seconds": 43_200, "max-tokens": 2 },
  };
  const second = {
    label: "Nightly release",
    "operator-choice": { delegable: true },
    grants: [
      { name: "merge", value: "example/release", delegable: true },
      { name: "publish", value: "example/nightly", delegable: false },
    ],
    directives: ["Never release on a Friday.", "Review logs.", "Run checks."],
    "lifetime-seconds": 14_400,
    limits: { "valid-for-seconds": 86_400, "max-tokens": 3 },
  };
  const cases = [
    {
      name: "wording-forward",
      draft: first,
      newer: second,
      sentences: [
        'Approving removes "Never release on a Friday.", which bob added in revision 2.',
        'Approving brings back "Notify release owners.", which bob removed in revision 2.',
        'Approving puts the affected directives in the order "Run checks.", "Review logs.", replacing the order "Review logs.", "Run checks." that bob set in revision 2.',
        'Approving makes the grant "merge=example/release" non-delegable, reversing the flag that bob set to delegable in revision 2.',
        'Approving removes the non-delegable grant "publish=example/nightly", which bob added in revision 2.',
        'Approving brings back the delegable grant "release" with a blank value, which bob removed in revision 2.',
        'Approving sets the label to "Release", replacing "Nightly release" that bob set in revision 2.',
        'Approving sets the operator choice to "Included, not delegable", replacing "Included, delegable" that bob set in revision 2.',
        'Approving sets the lifetime to "8 hours from signing", replacing "4 hours from signing" that bob set in revision 2.',
        'Approving sets the voucher validity to "Usable for 12 hours", replacing "Usable for 24 hours" that bob set in revision 2.',
        'Approving sets the voucher token limit to "2 tokens at most", replacing "3 tokens at most" that bob set in revision 2.',
      ],
    },
    {
      name: "wording-reverse",
      draft: second,
      newer: first,
      sentences: [
        'Approving removes "Notify release owners.", which bob added in revision 2.',
        'Approving brings back "Never release on a Friday.", which bob removed in revision 2.',
        'Approving puts the affected directives in the order "Review logs.", "Run checks.", replacing the order "Run checks.", "Review logs." that bob set in revision 2.',
        'Approving makes the grant "merge=example/release" delegable, reversing the flag that bob set to non-delegable in revision 2.',
        'Approving removes the delegable grant "release" with a blank value, which bob added in revision 2.',
        'Approving brings back the non-delegable grant "publish=example/nightly", which bob removed in revision 2.',
        'Approving sets the label to "Nightly release", replacing "Release" that bob set in revision 2.',
        'Approving sets the operator choice to "Included, delegable", replacing "Included, not delegable" that bob set in revision 2.',
        'Approving sets the lifetime to "4 hours from signing", replacing "8 hours from signing" that bob set in revision 2.',
        'Approving sets the voucher validity to "Usable for 24 hours", replacing "Usable for 12 hours" that bob set in revision 2.',
        'Approving sets the voucher token limit to "3 tokens at most", replacing "2 tokens at most" that bob set in revision 2.',
      ],
    },
  ];
  for (const { name, draft, newer, sentences } of cases) {
    const id = await createTemplate(page, name, draft);
    const sent = await submitRequest(page.request, baseURL ?? "", { ...proposal, ...draft, revises: id, replaces: 1 });
    expect(sent.status()).toBe(201);
    await revise(coworker.page, id, 1, newer);
    await page.goto(`/requests/${(await sent.json()).id}`);
    const losses = page.getByRole("region", { name: "Changes approval would undo" });
    await expect(losses.getByRole("listitem")).toHaveText(sentences);
    await expect(page.getByRole("button", { name: "Approve revision" })).toBeDisabled();
    await call(page, "DELETE", `/api/templates/${id}`);
  }
  await coworker.context.close();
  await operator.context.close();
});

test("a newer revision that the draft preserves needs no acceptance of losses", async ({ browser, baseURL }) => {
  const { context, page } = await signedIn(browser, baseURL ?? "", "preserving-reviewer");
  const id = await createTemplate(page, "proposal-preserving");
  const label = "Updated independently";
  const directives = [...CONTENT.directives, "Publish notes."];
  const sent = await submitRequest(page.request, baseURL ?? "", {
    ...proposal,
    revises: id,
    replaces: 1,
    label,
    directives,
  });
  expect(sent.status()).toBe(201);
  await page.goto(`/requests/${(await sent.json()).id}`);
  const approve = page.getByRole("button", { name: "Approve revision" });
  await expect(approve).toBeEnabled();
  await revise(page, id, 1, { label });
  await approve.click();
  await expect(page.getByRole("alert").filter({ hasText: "Approval was not saved" })).toContainText(
    "Your terms keep its changes.",
  );
  await expect(page.getByRole("region", { name: "Changes approval would undo" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Keep these terms and accept the losses" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: /^Load revision/ })).toHaveCount(0);
  await expect(approve).toBeEnabled();
  await approve.click();
  await expect(page.getByText(/Saved revision 3 of/)).toBeVisible();
  expect((await call(page, "GET", `/api/templates/${id}`)).directives).toEqual(directives);
  await call(page, "DELETE", `/api/templates/${id}`);
  await context.close();
});

test("a same-name replacement never becomes the destination of an open revision proposal", async ({
  browser,
  baseURL,
}) => {
  const { context, page } = await signedIn(browser, baseURL ?? "", "destination-owner");
  const id = await createTemplate(page, "proposal-deleted");
  const personal = await createTemplate(page, "proposal-personal", {}, "personal");
  const sent = await submitRequest(page.request, baseURL ?? "", { ...proposal, revises: id, replaces: 1 });
  expect(sent.status()).toBe(201);
  await page.goto(`/requests/${(await sent.json()).id}`);
  const destination = page.getByRole("combobox", { name: "Destination" });
  await expect(destination).toContainText("proposal-deleted · revision 1");
  await page.getByLabel("Label", { exact: true }).fill("Personal approval");
  await checkView(page, "proposal-current-revision");
  await call(page, "DELETE", `/api/templates/${id}`);
  const fresh = await createTemplate(page, "proposal-deleted", { label: "Different template" });
  await page.getByRole("button", { name: "Approve revision" }).click();
  const warning = page.getByRole("alert").filter({ hasText: "Approval was not saved" });
  await expect(warning).toBeFocused();
  await expect(warning).toBeInViewport({ ratio: 0.8 });
  await expect(warning).toContainText("proposal-deleted was deleted");
  await expect(destination).toContainText("Deleted template");
  await expect(page.getByRole("button", { name: "Approve revision" })).toBeDisabled();
  expect((await call(page, "GET", `/api/templates/${fresh}`)).revision).toBe(1);
  await checkView(page, "proposal-deleted-source");

  await page.getByRole("button", { name: "Choose destination" }).click();
  await expect(destination).toBeFocused();
  await chooseDestination(page, "destination-owner/proposal-personal · revision 1");
  await expect(page.getByText("The agent will learn only that its proposal was approved.")).toBeVisible();
  await page.getByRole("button", { name: "Approve revision" }).click();
  await expect(page.getByRole("link", { name: "destination-owner/proposal-personal" })).toBeVisible();
  await expect(page.getByText("The agent can see that it was approved.")).toBeVisible();
  await checkView(page, "proposal-approved-personal");
  const coworker = await signedIn(browser, baseURL ?? "", "other-reviewer");
  await coworker.page.goto(page.url());
  await expect(coworker.page.getByText("Request not found")).toBeVisible();
  await expect(coworker.page.getByText("destination-owner/proposal-personal")).toHaveCount(0);
  await coworker.context.close();
  await call(page, "DELETE", `/api/templates/${fresh}`);
  await call(page, "DELETE", `/api/templates/${personal}`);

  await context.close();
});

test("sets the name and scope of a new proposal, or denies it", async ({ browser, baseURL }) => {
  const { context, page } = await signedIn(browser, baseURL ?? "", "proposal-creator");
  const submit = async (name: string) => {
    const sent = await submitRequest(page.request, baseURL ?? "", { ...proposal, name });
    expect(sent.status()).toBe(201);
    await page.goto(`/requests/${(await sent.json()).id}`);
    await expect(page.getByRole("heading", { name: `New template proposal for ${name}` })).toBeVisible();
  };
  await submit("proposed-new-template");
  await page.goto("/requests");
  const row = page.getByRole("listitem").filter({ hasText: "New template proposed-new-template" });
  await expect(row).toBeVisible();
  await row.getByRole("link", { name: "Review" }).click();
  await expect(page.getByLabel("Name", { exact: true }).first()).toHaveValue("proposed-new-template");
  await expect(page.getByRole("button", { name: "Deny request" }).locator("..")).toHaveCSS("border-left-width", "1px");
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(page.getByRole("button", { name: "Deny request" }).locator("..")).toHaveCSS("border-top-width", "1px");
  await page.getByLabel("Name", { exact: true }).first().fill("approved-new-template");
  await page.getByRole("radio", { name: "Personal" }).check();
  await checkView(page, "proposal-new-personal");
  await page.getByRole("button", { name: "Approve and create" }).click();
  await expect(page.getByRole("link", { name: "proposal-creator/approved-new-template" })).toBeVisible();
  await expect(page.getByRole("heading", { name: "New template proposal for proposed-new-template" })).toBeVisible();
  await checkView(page, "proposal-approved-new");

  await submit("proposal-to-deny");
  await page.getByRole("button", { name: "Deny request" }).click();
  const dialog = page.getByRole("alertdialog");
  await expect(dialog.getByRole("heading", { name: "Deny the proposal for proposal-to-deny?" })).toBeVisible();
  await expect(dialog.getByText("Denying cannot be undone. Nothing will be saved.")).toBeVisible();
  await dialog.getByRole("button", { name: "Deny request" }).click();
  await expect(page.getByText("Denied", { exact: true })).toBeVisible();
  await expect(page.getByRole("heading", { name: "New template proposal for proposal-to-deny" })).toBeVisible();
  await expect(page.getByText("Nothing was saved.")).toBeVisible();
  expect(
    (await call(page, "GET", "/api/templates")).templates.some(
      ({ name }: { name: string }) => name === "proposal-to-deny",
    ),
  ).toBe(false);
  await checkView(page, "proposal-denied");
  const { templates } = await call(page, "GET", "/api/templates");
  const made = templates.find(({ name }: { name: string }) => name === "approved-new-template");
  await call(page, "DELETE", `/api/templates/${made.id}`);
  await context.close();
});

test("a new name collision refreshes destinations and unchanged terms cannot add a revision", async ({
  browser,
  baseURL,
}) => {
  const { context, page } = await signedIn(browser, baseURL ?? "", "name-reviewer");
  const sent = await submitRequest(page.request, baseURL ?? "", { ...proposal, name: "proposal-collision" });
  expect(sent.status()).toBe(201);
  const path = `/requests/${(await sent.json()).id}`;
  await page.goto(path);
  await expect(page.getByRole("button", { name: "Approve and create" })).toBeVisible();
  const id = await createTemplate(page, "proposal-collision", { label: "Edited in the draft" });
  await page.getByLabel("Label", { exact: true }).fill("Edited in the draft");
  await page.getByRole("button", { name: "Approve and create" }).click();
  await expect(page.getByText(/already has that name/)).toBeVisible();
  await chooseDestination(page, "proposal-collision · revision 1");
  await expect(page.getByLabel("Label", { exact: true })).toHaveValue("Edited in the draft");
  await expect(page.getByRole("button", { name: "Approve revision" })).toBeDisabled();
  await expect(page.getByText(/Revision 1 already holds these terms/)).toBeVisible();
  expect((await call(page, "GET", `/api${path}`)).status).toBe("pending");
  await page.getByLabel("Label", { exact: true }).fill("Now a different revision");
  await page.getByRole("button", { name: "Approve revision" }).click();
  await expect(page.getByText(/Saved revision 2 of/)).toBeVisible();
  await call(page, "DELETE", `/api/templates/${id}`);
  await context.close();
});

test("a competing decision displays the conflict without a save error toast", async ({ browser, baseURL }) => {
  const reviewer = await signedIn(browser, baseURL ?? "", "competing-reviewer");
  const decider = await signedIn(browser, baseURL ?? "", "competing-decider");
  for (const decision of ["approve", "deny"]) {
    const name = `proposal-competing-${decision}`;
    const sent = await submitRequest(reviewer.page.request, baseURL ?? "", { ...proposal, name });
    expect(sent.status()).toBe(201);
    const id = (await sent.json()).id;
    await reviewer.page.goto(`/requests/${id}`);
    await expect(reviewer.page.getByRole("button", { name: "Approve and create" })).toBeVisible();
    const result = await call(
      decider.page,
      "POST",
      `/api/requests/${id}/${decision}`,
      decision === "approve" ? { ...CONTENT, name, scope: "team" } : {},
    );
    try {
      await reviewer.page.getByRole("button", { name: "Approve and create" }).click();
      const notice = reviewer.page.getByRole("alert");
      await expect(notice).toContainText("Another operator has decided this request.");
      await expect(notice).toContainText(CONTENT.label);
      await expect(notice).toBeFocused();
      await expect(reviewer.page.getByRole("button", { name: "Approve and create" })).toHaveCount(0);
      await expect(reviewer.page.locator('[data-sonner-toast][data-type="error"]')).toHaveCount(0);
    } finally {
      if (decision === "approve") await call(decider.page, "DELETE", `/api/templates/${result.template.id}`);
    }
  }
  await reviewer.context.close();
  await decider.context.close();
});

test("opening a proposal after same-name recreation keeps the deleted destination", async ({ browser, baseURL }) => {
  const { context, page } = await signedIn(browser, baseURL ?? "", "deleted-before-review");
  const original = await createTemplate(page, "proposal-recreated");
  const sent = await submitRequest(page.request, baseURL ?? "", { ...proposal, revises: original, replaces: 1 });
  expect(sent.status()).toBe(201);
  const { id } = await sent.json();
  await call(page, "DELETE", `/api/templates/${original}`);
  const replacement = await createTemplate(page, "proposal-recreated", { label: "Replacement" });
  await page.goto(`/requests/${id}`);
  await expect(page.getByRole("combobox", { name: "Destination" })).toContainText("Deleted template");
  await expect(page.getByRole("button", { name: "Approve revision" })).toBeDisabled();
  expect((await call(page, "GET", `/api/requests/${id}`)).status).toBe("pending");
  expect((await call(page, "GET", `/api/templates/${replacement}`)).revision).toBe(1);
  await call(page, "DELETE", `/api/templates/${replacement}`);
  await context.close();
});

test("a competing decision is reported after the reviewer leaves the page", async ({ browser, baseURL }) => {
  const reviewer = await signedIn(browser, baseURL ?? "", "leaving-reviewer");
  const decider = await signedIn(browser, baseURL ?? "", "later-decider");
  const sent = await submitRequest(reviewer.page.request, baseURL ?? "", {
    ...proposal,
    name: "proposal-after-leaving",
  });
  expect(sent.status()).toBe(201);
  const { id } = await sent.json();
  await reviewer.page.goto(`/requests/${id}`);
  const release = await hold(reviewer.page, new RegExp(`/api/requests/${id}/approve$`));
  await reviewer.page.getByRole("button", { name: "Approve and create" }).click();
  await expect(reviewer.page.getByRole("button", { name: "Saving…" })).toBeDisabled();
  await reviewer.page.getByRole("link", { name: "Settings", exact: true }).click();
  await expect(reviewer.page.getByRole("heading", { name: "Settings" })).toBeVisible();
  await call(decider.page, "POST", `/api/requests/${id}/deny`, {});
  await release();
  await expect(reviewer.page.locator('[data-sonner-toast][data-type="error"]')).toContainText(
    "This request has already been decided.",
  );
  await expect(reviewer.page).toHaveURL(/\/settings$/);
  await reviewer.context.close();
  await decider.context.close();
});
