import { expect, test } from "@playwright/test";
import { submitRequest } from "./agent";
import { checkView } from "./check";
import { CONTENT, call, createTemplate, hold, revise, signedIn } from "./session";

const proposal = {
  ...CONTENT,
  kind: "template",
  "requested-by": { kind: "t3-thread", id: "proposing-thread" },
};

test("reviews an agent's revision against the current one and holds the editor while approval is pending", async ({
  browser,
  baseURL,
}) => {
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
  await revise(page, id, 1, { label: "Changed before review" });
  await page.goto("/requests");
  const row = page.getByRole("listitem").filter({ hasText: "proposing-thread" });
  await expect(row.getByText(/Template proposal/)).toBeVisible();
  await checkView(page, "proposal-in-requests");
  await row.getByRole("link", { name: "Review" }).click();
  await expect(page.getByRole("heading", { name: "Review template proposal" })).toBeVisible();
  await expect(page.getByText(/based on revision 1. Revision 2 is now current/)).toBeVisible();
  await expect(page.getByRole("heading", { name: "Changes to revision 2" })).toBeVisible();
  await expect(page.locator("dl").getByText("Publish the change log.", { exact: true })).toBeVisible();
  await checkView(page, "proposal-review");
  await page.getByLabel("Label", { exact: true }).fill("Approved release");
  await revise(page, id, 2, { label: "Changed while reviewing" });

  const approvalRoute = new RegExp(`/api/requests/${request}/approve$`);
  const release = await hold(page, approvalRoute);
  await page.getByRole("button", { name: "Approve revision" }).click();
  await expect(page.getByRole("button", { name: "Saving…" })).toBeDisabled();
  await expect(page.getByLabel("Destination")).toBeDisabled();
  await expect(page.getByLabel("Label", { exact: true })).toBeDisabled();
  await expect(page.getByRole("button", { name: "Deny request" })).toBeDisabled();
  await release();
  await expect(page.getByText(/Revision 3 was saved while you were reviewing/)).toBeVisible();
  await expect(page.getByRole("heading", { name: "Changes to revision 3" })).toBeVisible();
  await expect(page.getByLabel("Label", { exact: true })).toHaveValue("Approved release");
  expect((await call(page, "GET", `/api/requests/${request}`)).status).toBe("pending");
  await checkView(page, "proposal-stale-revision");

  await page.getByRole("button", { name: "Approve revision" }).click();
  await expect(page.getByRole("heading", { name: "Approved terms" })).toBeVisible();
  await expect(page.getByText(/Saved revision 4 of/)).toBeVisible();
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
  await expect(page.getByLabel("Destination")).toHaveValue(id);
  await call(page, "DELETE", `/api/templates/${id}`);
  const fresh = await createTemplate(page, "proposal-deleted", { label: "Different template" });
  await page.getByRole("button", { name: "Approve revision" }).click();
  await expect(page.getByText("The selected template was deleted. Choose where to save the proposal.")).toBeVisible();
  await expect(page.getByLabel("Destination")).toHaveValue(id);
  await expect(page.getByRole("button", { name: "Approve revision" })).toBeDisabled();
  expect((await call(page, "GET", `/api/templates/${fresh}`)).revision).toBe(1);
  await checkView(page, "proposal-deleted-source");

  await page.getByLabel("Destination").selectOption(personal);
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
    await expect(page.getByRole("heading", { name: "Review template proposal" })).toBeVisible();
  };
  await submit("proposed-new-template");
  await expect(page.getByLabel("Name", { exact: true }).first()).toHaveValue("proposed-new-template");
  await page.getByLabel("Name", { exact: true }).first().fill("approved-new-template");
  await page.getByRole("radio", { name: "Personal" }).check();
  await checkView(page, "proposal-new-personal");
  await page.getByRole("button", { name: "Approve and create" }).click();
  await expect(page.getByRole("link", { name: "proposal-creator/approved-new-template" })).toBeVisible();

  await submit("proposal-to-deny");
  await page.getByRole("button", { name: "Deny request" }).click();
  const dialog = page.getByRole("alertdialog");
  await expect(dialog.getByText(/closed without saving a revision/)).toBeVisible();
  await dialog.getByRole("button", { name: "Deny request" }).click();
  await expect(page.getByText("Denied", { exact: true })).toBeVisible();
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
