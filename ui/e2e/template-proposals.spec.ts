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
  const id = await createTemplate(page, "proposal-team");
  const sent = await submitRequest(page.request, baseURL ?? "", {
    ...proposal,
    revises: id,
    replaces: 1,
    directives: ["Do not merge until CI is green", "Publish the change log."],
  });
  expect(sent.status()).toBe(201);
  const request = (await sent.json()).id;
  await revise(page, id, 1, {
    label: "Changed before review",
    directives: [...CONTENT.directives, "Reviewers must check backups."],
  });
  await page.goto("/requests");
  const row = page.getByRole("listitem").filter({ hasText: "proposing-thread" });
  await expect(row.getByText("Revision of proposal-team", { exact: true })).toBeVisible();
  await checkView(page, "proposal-in-requests");
  await row.getByRole("link", { name: "Review" }).click();
  await expect(page.getByRole("heading", { name: "Revision proposal for proposal-team" })).toBeVisible();
  await expect(page.getByRole("alert").filter({ hasText: "The agent did not see revision 2" })).toBeVisible();
  const fromAgent = section(page, "What the agent proposed for proposal-team");
  await expect(fromAgent.getByText("Publish the change log.", { exact: true })).toBeVisible();
  await expect(fromAgent.getByText("Reviewers must check backups.")).toHaveCount(0);
  await expect(
    section(page, "Changes saved to proposal-team since revision 1").getByText("Reviewers must check backups."),
  ).toBeVisible();
  const comparison = section(page, "Changes to proposal-team, revision 2");
  await checkView(page, "proposal-review");
  await page.getByLabel("Label", { exact: true }).fill("Approved release");
  await expect(comparison.getByText("Approved release", { exact: true })).toBeVisible();
  await revise(page, id, 2, {
    label: "Changed while reviewing",
    directives: [...CONTENT.directives, "Reviewers must check backups.", "Keep the maintenance window."],
  });

  const approvalRoute = new RegExp(`/api/requests/${request}/approve$`);
  const release = await hold(page, approvalRoute);
  await page.getByRole("button", { name: "Approve revision" }).click();
  await expect(page.getByRole("button", { name: "Saving…" })).toBeDisabled();
  await expect(page.getByLabel("Destination")).toBeDisabled();
  await expect(page.getByLabel("Label", { exact: true })).toBeDisabled();
  await expect(page.getByRole("button", { name: "Deny request" })).toBeDisabled();
  await release();
  const warning = page.getByRole("alert").filter({ hasText: "Approval was not saved" });
  await expect(warning).toBeFocused();
  await expect(warning).toBeInViewport({ ratio: 0.8 });
  await expect(page.getByRole("button", { name: "Approve revision" })).toBeDisabled();
  await expect(section(page, "Changed since revision 2").getByText("Keep the maintenance window.")).toBeVisible();
  await expect(page.getByLabel("Label", { exact: true })).toHaveValue("Approved release");
  expect((await call(page, "GET", `/api/requests/${request}`)).status).toBe("pending");
  await checkView(page, "proposal-stale-revision");

  // A second refusal asks for a new review and focuses the new warning on a phone.
  await page.getByRole("button", { name: "Review revision 3" }).click();
  await expect(section(page, "Changed since revision 2").locator("..")).toBeFocused();
  await expect(section(page, "Changed since revision 2")).toBeInViewport();
  await page.getByRole("button", { name: "Use revision 3" }).click();
  await expect(
    section(page, "Changes to proposal-team, revision 3").getByText("Approved release", { exact: true }),
  ).toBeVisible();
  await page.setViewportSize({ width: 390, height: 844 });
  await revise(page, id, 3, { label: "One more change" });
  await page.getByRole("button", { name: "Approve revision" }).click();
  await expect(warning).toBeFocused();
  await expect(warning).toBeInViewport({ ratio: 0.8 });
  await expect(page.getByRole("button", { name: "Approve revision" })).toBeDisabled();
  await page.getByRole("button", { name: "Use revision 4" }).click();
  await page.getByRole("button", { name: "Approve revision" }).click();
  await expect(page.getByRole("heading", { name: "Approved terms" })).toBeVisible();
  await expect(page.getByText(/Saved revision 5 of/)).toBeVisible();
  await expect(section(page, "Approved terms").getByText("Approved release", { exact: true })).toBeVisible();
  expect((await call(page, "GET", `/api/templates/${id}`)).label).toBe("Approved release");
  await expect(page.getByRole("link", { name: "proposal-team" })).toHaveAttribute("href", `/templates/${id}`);
  await checkView(page, "proposal-approved-team");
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
  await checkView(page, "proposal-approved-new");

  await submit("proposal-to-deny");
  await page.getByRole("button", { name: "Deny request" }).click();
  const dialog = page.getByRole("alertdialog");
  await expect(dialog.getByText(/Nothing will be saved/)).toBeVisible();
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
    await reviewer.page.getByRole("button", { name: "Approve and create" }).click();
    await expect(reviewer.page.getByText("This request was already decided")).toBeVisible();
    await expect(reviewer.page.getByText("This request has already been decided.")).toBeVisible();
    await expect(reviewer.page.locator('[data-sonner-toast][data-type="error"]')).toHaveCount(0);
    if (decision === "approve") await call(decider.page, "DELETE", `/api/templates/${result.template.id}`);
  }
  await reviewer.context.close();
  await decider.context.close();
});
