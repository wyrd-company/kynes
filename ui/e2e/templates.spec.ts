import { type BrowserContext, expect, type Locator, type Page, test } from "@playwright/test";
import { submitRequest } from "./agent";
import { checkView, marks } from "./check";
import { call, comeBack, createTemplate, revise, signedIn } from "./session";

// Templates, for two operators of the same service. The service keeps its state between the tests, which run in order.
test.describe.configure({ mode: "serial" });

const MINE = "carol";
const OTHERS = "dave";

let origin = "";
let carol: { context: BrowserContext; page: Page };
let dave: { context: BrowserContext; page: Page };

test.beforeAll(async ({ browser, baseURL }) => {
  origin = baseURL ?? "";
  carol = await signedIn(browser, origin, MINE);
  dave = await signedIn(browser, origin, OTHERS);
  await call(carol.page, "POST", "/api/key");
});

test.afterAll(async () => {
  await carol.context.close();
  await dave.context.close();
});

const nav = (page: Page, name: string) => page.getByRole("navigation", { name: "Main" }).getByRole("link", { name });
const heading = (page: Page, name: string) => page.getByRole("heading", { level: 1, name, exact: true });

/** The view is no wider than a phone, so nothing in it is cut off or scrolls sideways. */
async function fitsAPhone(page: Page) {
  const size = page.viewportSize();
  await page.setViewportSize({ width: 390, height: 844 });
  const wide = await page.evaluate(() =>
    document.documentElement.scrollWidth <= window.innerWidth
      ? []
      : [...document.querySelectorAll("main *")]
          .filter((element) => element.getBoundingClientRect().right > window.innerWidth)
          .map((element) => `${element.tagName} ${element.textContent?.slice(0, 40)}`),
  );
  expect(wide, `wider than a phone at ${page.url()}`).toEqual([]);
  if (size) await page.setViewportSize(size);
}

test("an operator creates a personal template with a value left blank", async () => {
  const { page } = carol;
  await nav(page, "Templates").click();
  await expect(page.getByRole("heading", { name: "No templates yet" })).toBeVisible();
  await checkView(page, "templates-first-use");
  await page.getByRole("link", { name: "New template" }).first().click();
  await expect(heading(page, "New template")).toBeVisible();
  // It starts as the operator's own, and says what the team would see before that is chosen.
  await expect(page.getByRole("radio", { name: "Personal" })).toBeChecked();
  await expect(page.getByText("Every operator can read, change and delete it")).toBeVisible();

  // What is missing is said beside the first field that lacks it.
  await page.getByRole("button", { name: "Save template" }).click();
  await expect(page.getByLabel("Name").first()).toBeFocused();
  await expect(page.getByText("Give the template a name.")).toBeVisible();
  await expect(page.getByText("Give a label.")).toBeVisible();
  await checkView(page, "template-new-rejected");

  await page.getByLabel("Name").first().fill("merge-any");
  await expect(page.getByText(`Written ${MINE}/merge-any.`)).toBeVisible();
  await page.getByLabel("Label").fill("Merge one repository");
  const grant = page.getByRole("group", { name: "Grant 1" });
  await grant.getByLabel("Name").fill("merge");
  await expect(grant.getByText("Left blank: whoever uses the template gives the value.")).toBeVisible();
  const lifetime = page.getByRole("group", { name: "Time to live" });
  await expect(lifetime.getByRole("radio", { name: "24 hours" })).toBeChecked();
  await expect(lifetime.getByRole("radio", { name: "Until a date" })).toHaveCount(0);
  // By keyboard: Tab reaches the choice at what is chosen, and an arrow key, held as long as a person does, changes it.
  await page.getByRole("button", { name: "Add directive" }).focus();
  await page.keyboard.press("Tab");
  await expect(lifetime.getByRole("radio", { name: "24 hours" })).toBeFocused();
  await page.keyboard.press("ArrowLeft", { delay: 50 });
  await expect(lifetime.getByRole("radio", { name: "8 hours" })).toBeFocused();
  await expect(lifetime.getByRole("radio", { name: "8 hours" })).toBeChecked();
  await page.getByRole("group", { name: "The voucher can be used for" }).getByRole("radio", { name: "7 days" }).click();
  await page.getByLabel("Most tokens it yields").fill("five");
  await page.getByRole("button", { name: "Save template" }).click();
  await expect(page.getByLabel("Most tokens it yields")).toBeFocused();
  await page.getByLabel("Most tokens it yields").fill("5");
  await checkView(page, "template-new");
  await fitsAPhone(page);
  await page.getByRole("button", { name: "Save template" }).click();

  await expect(heading(page, `${MINE}/merge-any`)).toBeVisible();
  const main = page.getByRole("main");
  await expect(main).toContainText("merge = left blank");
  await expect(main).toContainText("8 hours from signing");
  await expect(main).toContainText("Usable for 7 days, 5 tokens at most");
  await checkView(page, "template-personal");
});

test("another operator never sees a personal template, and sees the team's", async () => {
  const [{ page: mine }, { page: others }] = [carol, dave];
  await expect(heading(mine, `${MINE}/merge-any`)).toBeVisible();
  const url = mine.url();
  await others.goto("/templates");
  await expect(others.getByRole("heading", { name: "No templates yet" })).toBeVisible();
  for (const view of [url, `${url}/edit`, `/tokens/new?template=${url.split("/").pop()}`]) {
    await others.goto(view);
    await expect(others.getByText("Template not found")).toBeVisible();
    await expect(others.getByText("merge-any")).toHaveCount(0);
  }
  await checkView(others, "template-not-found");

  // The same name is free for them and for the team.
  await others.goto("/templates/new");
  await others.getByLabel("Name").first().fill("merge-any");
  await others.getByLabel("Label").fill("Merge any repository");
  await others.getByRole("radio", { name: "Team" }).click();
  await expect(
    others.getByText("This is a team template: every operator and every authenticated client can read"),
  ).toBeVisible();
  await others.getByRole("button", { name: "Save template" }).click();
  await expect(heading(others, "merge-any")).toBeVisible();
  await others.goto("/templates/new");
  await others.getByLabel("Name").first().fill("merge-any");
  await others.getByLabel("Label").fill("Again");
  await others.getByRole("radio", { name: "Team" }).click();
  await others.getByRole("button", { name: "Save template" }).click();
  await expect(others.getByText("There is already a team template named merge-any.")).toBeVisible();
  await expect(others.getByLabel("Name").first()).toBeFocused();

  await createTemplate(others, "release");
  await mine.goto("/templates");
  await expect(mine.getByRole("list", { name: "Team templates" }).getByRole("heading")).toHaveText([
    "merge-any",
    "release",
  ]);
  await expect(mine.getByRole("list", { name: "Your templates" })).toContainText(`${MINE}/merge-any`);
  await expect(mine.getByRole("list", { name: "Team templates" })).toContainText(`Revision 1${OTHERS} on`);
  await checkView(mine, "templates");
  await fitsAPhone(mine);
});

test("a token started from a template asks for what is blank and counts its lifetime from signing", async () => {
  const { page } = carol;
  await page.goto("/templates");
  const release = page
    .getByRole("listitem")
    .filter({ has: page.getByRole("heading", { name: "release", exact: true }) });
  await release.getByRole("link", { name: "Open" }).click();
  await expect(page.getByRole("heading", { name: "Revision 1" })).toBeVisible();
  // What is on the page is older than the template by then, and the token starts from the template as it is.
  const id = page.url().split("/").pop() ?? "";
  await revise(dave.page, id, 1, { label: "Kynes release, revised", "lifetime-seconds": 5400 });
  await page.getByRole("link", { name: "New token" }).last().click();
  await expect(page.getByText("Filled in from release, revision 2.")).toBeVisible();
  await expect(page.getByLabel("Label")).toHaveValue("Kynes release, revised");

  const blank = page.getByRole("group", { name: "Grant 2" });
  await expect(blank.getByLabel("Name")).toHaveValue("release");
  // Nothing in it can be taken for a value.
  await expect(blank.getByText("The template leaves this value to you.")).toBeVisible();
  await expect(blank.getByLabel("Value")).not.toHaveAttribute("placeholder");
  await page.getByLabel("Id").fill("release-thread");
  await page.getByRole("button", { name: "Preview" }).click();
  await expect(blank.getByLabel("Value")).toBeFocused();
  await expect(blank.getByText("Give the grant a value.")).toBeVisible();
  const ttl = page.getByRole("group", { name: "Time to live" });
  await expect(ttl.getByRole("radio", { name: "1 hour 30 minutes" })).toBeChecked();
  await expect(ttl).toContainText(/Expires 1 hour 30 minutes from signing: .* if you sign it now\./);
  await checkView(page, "new-token-from-template");
  await fitsAPhone(page);

  // A duration that is not among the usual ones stays on offer after another one was tried.
  await ttl.getByRole("radio", { name: "8 hours" }).click();
  await ttl.getByRole("radio", { name: "1 hour 30 minutes" }).click();
  await blank.getByLabel("Value").fill("wyrd-company/kynes");
  await page.getByRole("button", { name: "Preview" }).click();
  await expect(page.getByRole("region", { name: "Preview" })).toContainText("Expires1 hour 30 minutes from signing");
  await expect(page.getByText("The times above are an example")).toContainText("1 hour 30 minutes from its signing");
  await checkView(page, "new-token-from-template-preview");
  const signing = page.waitForRequest(
    (request) => request.url().endsWith("/api/tokens") && request.method() === "POST",
  );
  await page.getByRole("button", { name: "Sign token" }).click();
  expect((await signing).postDataJSON()).toMatchObject({ "expires-at": null, "lifetime-seconds": 5400 });
  await expect(heading(page, "Token signed")).toBeVisible();
  await expect(page.getByRole("main")).toContainText(/Expires.* P[SD]T, 1 hour 30 minutes from signing/);
  const [token] = (await call(page, "GET", "/api/tokens")).tokens;
  expect(Date.parse(token["expires-at"]) - Date.parse(token["issued-at"])).toBe(5_400_000);
});

test("filling the form in from a template keeps the subject, and can be undone until something else changes", async () => {
  const { page } = carol;
  const gone = await createTemplate(dave.page, "soon-gone");
  await page.goto("/tokens/new");
  await page.getByLabel("Id").fill("my-thread");
  await page.getByLabel("Label").fill("My own label");
  const picker = page.getByRole("combobox", { name: "Start from a template" });
  await picker.click();
  await page.getByRole("option", { name: "release", exact: true }).click();
  await expect(page.getByLabel("Label")).toHaveValue("Kynes release, revised");
  await expect(page.getByLabel("Id")).toHaveValue("my-thread");
  await checkView(page, "new-token-filled-in");
  await page.getByRole("button", { name: "Undo" }).click();
  await expect(page.getByLabel("Label")).toHaveValue("My own label");
  await expect(picker).toContainText("Choose a template");
  // Chosen again after someone else changed it, it fills in what they saved.
  const { templates } = await call(page, "GET", "/api/templates");
  const release = templates.find((template: { name: string }) => template.name === "release");
  await revise(dave.page, release.id, 2, { label: "Kynes release, revised twice" });
  await picker.click();
  await page.getByRole("option", { name: "release", exact: true }).click();
  await expect(page.getByText("Filled in from release, revision 3.")).toBeVisible();
  await expect(page.getByLabel("Label")).toHaveValue("Kynes release, revised twice");
  await page.getByRole("button", { name: "Undo" }).click();

  // One that has been deleted since the list was read changes nothing.
  await call(dave.page, "DELETE", `/api/templates/${gone}`);
  await picker.click();
  await page.getByRole("option", { name: "soon-gone" }).click();
  await expect(page.getByText("That template has been deleted. Your form is as it was.")).toBeVisible();
  await expect(page.getByLabel("Label")).toHaveValue("My own label");

  await picker.click();
  await page.getByRole("option", { name: "release", exact: true }).click();
  await page.getByLabel("Label").fill("Changed since");
  await expect(page.getByText("Filled in from release, revision 3.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Undo" })).toHaveCount(0);
});

test("an operator revises, compares and restores a template", async () => {
  const { page } = carol;
  await createTemplate(page, "nightly");
  await page.goto("/templates");
  const nightly = page.getByRole("listitem").filter({ has: page.getByRole("heading", { name: "nightly" }) });
  await nightly.getByRole("link", { name: "Open" }).click();
  await expect(page.getByRole("heading", { name: "Compare revisions" })).toHaveCount(0);
  await page.getByRole("link", { name: "Edit" }).click();
  await expect(heading(page, "Edit nightly")).toBeVisible();
  // Unchanged, there is nothing to save. Its name and scope are not fields.
  const save = page.getByRole("button", { name: "Save as revision 2" });
  await expect(save).toBeDisabled();
  await expect(page.getByText("This is what revision 1 holds.")).toBeVisible();
  await expect(page.getByRole("radio", { name: "Team" })).toHaveCount(0);
  await page.getByLabel("Label").fill("Nightly release");
  await page.getByRole("button", { name: "Remove grant 2" }).click();
  await page.getByRole("button", { name: "Add grant" }).click();
  await page.getByRole("group", { name: "Grant 2" }).getByLabel("Name").fill("deploy");
  await page.getByRole("group", { name: "Time to live" }).getByRole("radio", { name: "No expiry" }).click();
  await expect(page.getByText("Unsaved changes")).toBeVisible();
  await checkView(page, "template-edit");
  await save.click();

  await expect(page.getByText("Saved revision 2 of nightly.")).toBeVisible();
  await expect(page.getByRole("heading", { name: "Revision 2" })).toBeVisible();
  const compare = page.locator("section").filter({ has: page.getByRole("heading", { name: "Compare revisions" }) });
  for (const text of [
    "BeforeKynes release",
    "AfterNightly release",
    "Removedrelease = left blanknot delegable",
    "Addeddeploy = left blanknot delegable",
    "Before8 hours from signing",
    "AfterNo expiry",
  ])
    await expect(compare).toContainText(text);
  await checkView(page, "template-compare");
  await fitsAPhone(page);

  // Any two compare, in either direction.
  await compare.getByRole("combobox", { name: "From" }).click();
  await page.getByRole("option", { name: "Revision 2" }).click();
  await compare.getByRole("combobox", { name: "To" }).click();
  await page.getByRole("option", { name: "Revision 1" }).click();
  await expect(compare).toContainText("BeforeNightly release");

  const revisions = page.getByRole("list", { name: "Revisions" });
  await revisions.getByRole("button", { name: "Show what revision 1 holds" }).click();
  await expect(revisions.getByRole("listitem").filter({ hasText: "Revision 1" })).toContainText("Kynes release");
  await revisions.getByRole("link", { name: "Restore revision 1" }).click();
  await expect(heading(page, "Restore nightly")).toBeVisible();
  await expect(page.getByLabel("Label")).toHaveValue("Kynes release");
  await checkView(page, "template-restore");
  await page.getByRole("button", { name: "Save as revision 3" }).click();
  await expect(page.getByRole("heading", { name: "Revision 3" })).toBeVisible();
  await expect(revisions.getByRole("listitem")).toHaveCount(3);
});

test("the second of two changes written from the same revision shows the difference and asks again", async () => {
  const { page } = carol;
  const id = await createTemplate(page, "contested");
  await page.goto(`/templates/${id}/edit`);
  await page.getByLabel("Label").fill("Carol's label");
  await revise(dave.page, id, 1, { "lifetime-seconds": 3600 });
  // Coming back to the tab reads everything again. What carol has seen stays what the form started from.
  await comeBack(page);
  await page.getByRole("button", { name: "Save as revision 2" }).click();

  const conflict = page.getByRole("alert").filter({ hasText: "Your changes are not saved" });
  await expect(conflict).toContainText(`Revision 2 was saved while you were editing, by ${OTHERS} on`);
  await expect(conflict).toBeFocused();
  const section = (name: string) =>
    page.locator("section").filter({ has: page.getByRole("heading", { name, exact: true }) });
  await expect(section("Changed since revision 1")).toContainText("Before8 hours from signingAfter1 hour from signing");
  const yours = section("What this changes in revision 2");
  await expect(yours).toContainText("BeforeKynes releaseAfterCarol's label");
  await expect(yours).toContainText("Before1 hour from signingAfter8 hours from signing");
  await checkView(page, "template-conflict");
  await fitsAPhone(page);
  expect((await call(page, "GET", `/api/templates/${id}`)).label, "nothing was added").toBe("Kynes release");

  // Taking over the other's change shows at once. Two more revisions come before carol saves, and she is asked again.
  await page.getByRole("group", { name: "Time to live" }).getByRole("radio", { name: "1 hour", exact: true }).click();
  await expect(yours).not.toContainText("1 hour from signing");
  await revise(dave.page, id, 2, { "lifetime-seconds": 3600, directives: [] });
  await revise(dave.page, id, 3, { "lifetime-seconds": 3600, directives: ["Ask first"] });
  await page.getByRole("button", { name: "Save as revision 3" }).click();
  await expect(conflict).toContainText("2 revisions were saved while you were editing, the last one by dave");
  await expect(section("Changed since revision 2")).toContainText("AddedAsk first");
  await page.getByRole("button", { name: "Save as revision 5" }).click();
  await expect(page.getByRole("heading", { name: "Revision 5" })).toBeVisible();
  const { revisions } = await call(page, "GET", `/api/templates/${id}/revisions`);
  expect(revisions.map((revision: { "revised-by": string }) => revision["revised-by"])).toEqual([
    MINE,
    OTHERS,
    OTHERS,
    OTHERS,
    MINE,
  ]);
  expect([revisions[0].label, revisions[0]["lifetime-seconds"]]).toEqual(["Carol's label", 3600]);

  // The other way out is to drop one's own.
  await page.getByRole("link", { name: "Edit" }).click();
  await page.getByLabel("Label").fill("Never saved");
  await revise(dave.page, id, 5, { label: "Carol's label", "lifetime-seconds": 60 });
  await page.getByRole("button", { name: "Save as revision 6" }).click();
  await page.getByRole("button", { name: "Drop my changes" }).click();
  await expect(page.getByRole("heading", { name: "Revision 6" })).toBeVisible();
  await expect(page.getByRole("main")).not.toContainText("Never saved");
});

test("what someone else does to a template reaches a view of it and not a form that was begun", async () => {
  const { page } = carol;
  // They delete it while it is on the page.
  const read = await createTemplate(page, "read-meanwhile");
  await page.goto(`/templates/${read}`);
  await expect(page.getByRole("heading", { name: "Revision 1" })).toBeVisible();
  await call(dave.page, "DELETE", `/api/templates/${read}`);
  await comeBack(page);
  await expect(page.getByText("Template not found")).toBeVisible();

  // They change and delete it while a token is filled in from it, which is signed as it was filled in.
  const used = await createTemplate(page, "used-meanwhile", { grants: [] });
  await page.goto(`/tokens/new?template=${used}`);
  await page.getByLabel("Id").fill("a-thread");
  await revise(dave.page, used, 1, { label: "Not what carol saw" });
  await comeBack(page);
  await call(dave.page, "DELETE", `/api/templates/${used}`);
  await comeBack(page);
  await expect(page.getByText("Filled in from used-meanwhile, revision 1.")).toBeVisible();
  await expect(page.getByLabel("Label")).toHaveValue("Kynes release");
  await page.getByRole("button", { name: "Preview" }).click();
  await page.getByRole("button", { name: "Sign token" }).click();
  await expect(heading(page, "Token signed")).toBeVisible();
  await expect(page.getByRole("main")).toContainText("Kynes release");

  // They change it and change it back while it is edited: the content is what carol saw, and the revision is not.
  const back = await createTemplate(page, "changed-back");
  await page.goto(`/templates/${back}/edit`);
  await page.getByLabel("Label").fill("Mine");
  await revise(dave.page, back, 1, { label: "Theirs" });
  await revise(dave.page, back, 2, {});
  await page.getByRole("button", { name: "Save as revision 2" }).click();
  await expect(page.getByText("Revision 3 holds the same as revision 1.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Save as revision 4" })).toBeEnabled();
});

test("a change by someone else that cannot be loaded is asked for again, and so is one that is gone by then", async () => {
  const { page } = carol;
  const id = await createTemplate(page, "unreadable");
  await page.goto(`/templates/${id}/edit`);
  await page.getByLabel("Label").fill("Mine");
  await revise(dave.page, id, 1, { label: "Theirs" });
  const answer = async (status: number, body: object) => {
    await page.unroute("**/revisions");
    await page.route("**/revisions", (route) =>
      route.request().method() === "GET" ? route.fulfill({ status, json: body }) : route.continue(),
    );
  };
  await answer(400, { code: "bad-request", message: "Not now." });
  const save = page.getByRole("button", { name: "Save as revision 2" });
  await save.click();
  await expect(page.getByText("that change could not be loaded. Not now.")).toBeVisible();
  await expect(save).toBeEnabled();
  await page.unroute("**/revisions");
  await save.click();
  await expect(page.getByText("Revision 2 was saved while you were editing")).toBeVisible();

  await revise(dave.page, id, 2, { label: "Theirs again" });
  await answer(404, { code: "not-found", message: "There is no template with that id." });
  await page.getByRole("button", { name: "Save as revision 3" }).click();
  await expect(page.getByRole("alert").filter({ hasText: "This template has been deleted" })).toBeFocused();
  await expect(page.getByLabel("Label")).toHaveValue("Mine");
  await page.unroute("**/revisions");
});

test("a change whose answer was lost is not saved twice", async () => {
  const { page } = carol;
  const id = await createTemplate(page, "lost-answer");
  await page.goto(`/templates/${id}/edit`);
  await page.getByLabel("Label").fill("Saved once");
  await page.route("**/revisions", async (route) => {
    if (route.request().method() !== "POST") return route.continue();
    await route.fetch();
    await route.abort();
  });
  await page.getByRole("button", { name: "Save as revision 2" }).click();
  await expect(page.getByText("Kynes could not be reached.")).toBeVisible();
  await expect(page.getByLabel("Label")).toHaveValue("Saved once");
  await checkView(page, "template-not-saved");
  await page.unroute("**/revisions");
  await page.getByRole("button", { name: "Save as revision 2" }).click();
  await expect(page.getByText("Revision 2 of lost-answer already holds what you wrote.")).toBeVisible();
  await expect(page.getByRole("list", { name: "Revisions" }).getByRole("listitem")).toHaveCount(2);
});

test("what was written for a template that is deleted meanwhile is kept and can become a new one", async () => {
  const { page } = carol;
  const id = await createTemplate(page, "deleted-meanwhile");
  await page.goto(`/templates/${id}/edit`);
  await page.getByLabel("Label").fill("Worth keeping");
  await call(dave.page, "DELETE", `/api/templates/${id}`);
  const later = await createTemplate(dave.page, "deleted-meanwhile");
  await page.getByRole("button", { name: "Save as revision 2" }).click();
  await expect(page.getByRole("alert").filter({ hasText: "This template has been deleted" })).toBeFocused();
  await expect(page.getByLabel("Label")).toHaveValue("Worth keeping");
  await checkView(page, "template-deleted-meanwhile");
  await page.getByRole("button", { name: "Make a new template" }).click();
  await expect(page.getByLabel("Label")).toHaveValue("Worth keeping");
  await expect(page.getByRole("radio", { name: "Team" })).toBeChecked();
  // The later template of that name is another one, and stays as it is.
  await page.getByRole("button", { name: "Save template" }).click();
  await expect(page.getByText("There is already a team template named deleted-meanwhile.")).toBeVisible();
  expect((await call(page, "GET", `/api/templates/${later}`)).revision).toBe(1);
  await page.getByLabel("Name").first().fill("kept");
  await page.getByRole("button", { name: "Save template" }).click();
  await expect(heading(page, "kept")).toBeVisible();
});

test("deleting a template says what goes, and one that is gone already is no error", async () => {
  const { page } = carol;
  const id = await createTemplate(page, "to-delete");
  await page.goto(`/templates/${id}`);
  await expect(page.getByRole("heading", { name: "Revision 1" })).toBeVisible();
  await revise(dave.page, id, 1, { label: "Saved since" });
  await page.getByRole("button", { name: "Delete" }).click();
  const dialog = page.getByRole("alertdialog");
  await expect(dialog).toContainText(
    `This deletes the template and its 2 revisions for every operator. The latest is revision 2, saved by ${OTHERS}.`,
  );
  await expect(dialog.getByRole("button", { name: "Cancel" })).toBeFocused();
  await checkView(page, "template-delete");
  await page.keyboard.press("Escape");
  await expect(page.getByRole("button", { name: "Delete" })).toBeFocused();
  await page.getByRole("button", { name: "Delete" }).click();
  await dialog.getByRole("button", { name: "Delete template" }).click();
  await expect(page).toHaveURL(/\/templates$/);
  await expect(page.getByText("Deleted the template to-delete.")).toBeVisible();
  await expect(page.getByRole("heading", { name: "to-delete" })).toHaveCount(0);

  const twice = await createTemplate(page, "deleted-twice");
  await page.goto(`/templates/${twice}`);
  await page.getByRole("button", { name: "Delete" }).click();
  await expect(dialog).toContainText("This deletes the template and its only revision");
  await call(dave.page, "DELETE", `/api/templates/${twice}`);
  await dialog.getByRole("button", { name: "Delete template" }).click();
  await expect(page.getByText("The template deleted-twice was already deleted.")).toBeVisible();
});

test("a token row reopens its template draft with its lifetime, and a fixed expiry is not converted", async () => {
  const { page } = carol;
  const sign = (label: string, time: object) =>
    call(page, "POST", "/api/tokens", {
      label,
      subject: { kind: "other", id: "someone" },
      grants: [{ name: "merge", value: "wyrd-company/kynes", delegable: true }],
      ...time,
    });
  await sign("Eight hours", { "lifetime-seconds": 28_800 });
  await sign("Until a date", { "expires-at": "2036-01-01T08:00:00Z" });
  await page.goto("/tokens");
  await checkView(page, "tokens-save-as-template");
  await fitsAPhone(page);
  const open = (label: string) => {
    const item = page.getByRole("listitem").filter({ has: page.getByRole("heading", { name: label, exact: true }) });
    return item.getByRole("link", { name: "Save as template" }).click();
  };
  const ttl = page.getByRole("group", { name: "Time to live" });
  const name = page.getByRole("textbox", { name: "Name", exact: true });
  await open("Eight hours");
  await expect(page.getByLabel("Label")).toHaveValue("Eight hours");
  await expect(ttl.getByRole("radio", { name: "8 hours" })).toBeChecked();
  await expect(page.getByText("someone")).toHaveCount(0);
  await name.fill("from-eight-hours");
  await page.getByLabel("Label", { exact: true }).fill("Edited terms from the token row");
  await page.goBack();
  await open("Eight hours");
  await expect(name).toHaveValue("from-eight-hours");
  await expect(page.getByLabel("Label", { exact: true })).toHaveValue("Edited terms from the token row");
  await checkView(page, "template-reopened-from-token-row");

  await page.goBack();
  await open("Until a date");
  await expect(page.getByLabel("Label")).toHaveValue("Until a date");
  await expect(name).toHaveValue("");
  await expect(ttl.getByRole("radio", { checked: true })).toHaveCount(0);
  await expect(ttl).toContainText("ends at a fixed time");
  await page.getByLabel("Name").first().fill("from-a-token");
  await page.getByRole("button", { name: "Save template" }).click();
  await expect(ttl.getByText("Choose how long each token lasts, or no expiry.", { exact: true })).toBeVisible();
  await expect(ttl.getByRole("radio", { name: "1 hour", exact: true })).toBeFocused();
  await expect(heading(page, "New template")).toBeVisible();
  await checkView(page, "template-from-a-date");
  await ttl.getByRole("radio", { name: "24 hours" }).click();
  await page.getByRole("group", { name: "Grant 1" }).getByLabel("Value").fill("");
  await page.getByRole("button", { name: "Save template" }).click();
  await expect(heading(page, `${MINE}/from-a-token`)).toBeVisible();
  await expect(page.getByRole("main")).toContainText("24 hours from signing");
});

test("what a token form or a request holds is saved as a template, and the form is as it was afterwards", async ({
  request,
}) => {
  const { page } = carol;
  await page.goto("/tokens/new");
  await page.getByLabel("Label").fill("From the form");
  await page.getByLabel("Id").fill("my-thread");
  await page.getByRole("button", { name: "Save as template" }).click();
  await expect(heading(page, "Save as template")).toBeVisible();
  await checkView(page, "new-token-save-as-template");
  await page.getByLabel("Name").first().fill("from-the-form");
  await page.getByRole("button", { name: "Save template" }).click();
  await expect(page.getByText(`Saved the template ${MINE}/from-the-form.`)).toBeVisible();
  await expect(heading(page, "New token")).toBeVisible();
  await expect(page.getByLabel("Label")).toHaveValue("From the form");
  await expect(page.getByLabel("Id")).toHaveValue("my-thread");

  const submitted = await submitRequest(request, origin, {
    label: "Asked for by an agent",
    subject: { kind: "t3-thread", id: "agent-thread" },
    grants: [{ name: "merge", value: "wyrd-company/kynes", delegable: false }],
    "lifetime-seconds": 5400,
  });
  expect(submitted.status()).toBe(201);
  const { id } = await submitted.json();
  await page.goto(`/requests/${id}`);
  const ttl = page.getByRole("group", { name: "Time to live" });
  await expect(ttl.getByRole("radio", { name: "1 hour 30 minutes" })).toBeChecked();
  await expect(ttl).toContainText("Expires 1 hour 30 minutes from signing");
  await page.getByLabel("Label").fill("Asked for (edited)");
  await page.getByRole("button", { name: "Save as template" }).click();
  await expect(page.getByLabel("Label")).toHaveValue("Asked for (edited)");
  await page.getByRole("button", { name: "Back to the request" }).click();
  await expect(heading(page, "Review token request")).toBeVisible();
  await expect(page.getByLabel("Label")).toHaveValue("Asked for (edited)");
  await page.getByRole("button", { name: "Preview" }).click();
  await page.getByRole("button", { name: "Approve and sign token" }).click();
  await expect(heading(page, "Token signed")).toBeVisible();
  await expect(page.getByRole("main")).toContainText("1 hour 30 minutes from signing");
  // A decided request does not offer it: the token it links to does.
  await page.goto(`/requests/${id}`);
  await expect(page.getByText("Approved", { exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "Save as template" })).toHaveCount(0);
  await expect(page.getByRole("main")).toContainText("1 hour 30 minutes from signing");
});

test("a long name, a long label and hidden characters fit and show", async () => {
  const { page } = carol;
  const name = "a".repeat(80);
  const id = await createTemplate(page, name, {
    label: `Invoice\u202E${"x".repeat(150)}`,
    grants: [{ name: "merge", value: `staging\u200B${"y".repeat(120)}`, delegable: true }],
  });
  for (const view of ["/templates", `/templates/${id}`, `/templates/${id}/edit`, `/tokens/new?template=${id}`]) {
    await page.goto(view);
    for (const mark of ["U+202E", "U+200B"]) await expect(marks(page, mark).first()).toBeVisible();
    await fitsAPhone(page);
  }
  await page.goto(`/templates/${id}`);
  await checkView(page, "template-long");
  await page.getByRole("button", { name: "Delete" }).click();
  await fitsAPhone(page);
  await page.keyboard.press("Escape");
  await call(page, "DELETE", `/api/templates/${id}`);
});

const whollyFromAgent = "The agent supplied every field in this request.";

test("an ordinary request attributes all fields together before and after a decision", async ({ request }) => {
  const page = carol.page;
  const receipt = await submitRequest(request, origin, {
    label: "Prepare the deployment",
    subject: { kind: "t3-thread", id: "deployment-agent" },
    "operator-choice": { delegable: false },
    grants: [{ name: "deploy", value: "staging", delegable: true }],
    directives: ["Check CI before deploying"],
    "lifetime-seconds": 3600,
  });
  expect(receipt.status()).toBe(201);
  const { id, "review-url": url } = await receipt.json();
  await page.goto(url);
  await expect(heading(page, "Review token request")).toBeVisible();
  await expect(page.getByText(whollyFromAgent, { exact: true })).toHaveCount(1);
  await expect(page.getByRole("group", { name: "Subject", exact: true }).getByLabel("Id")).toHaveValue(
    "deployment-agent",
  );
  const mark = page.getByText(/^(?:(?:Grant|Value|Operator choice) )?From (?:agent|template)$/);
  await expect(mark).toHaveCount(0);
  await checkView(page, "ordinary-request-pending");

  await call(page, "POST", `/api/requests/${id}/deny`, {});
  await page.goto(url);
  await expect(page.getByText("Denied", { exact: true })).toBeVisible();
  await expect(page.getByText(whollyFromAgent, { exact: true })).toHaveCount(1);
  await expect(mark).toHaveCount(0);
  await checkView(page, "ordinary-request-decided");
});

test("a request that a voucher approved shows no source for its fields, also while its token is not stored", async ({
  request,
}) => {
  const page = carol.page;
  const { text } = (await call(page, "POST", "/api/vouchers", {
    label: "Prepare any deployment",
    "operator-choice": { delegable: true },
    grants: [{ name: "deploy", value: "staging", delegable: true }],
    directives: ["Check CI before deploying"],
    "lifetime-seconds": 3600,
    limits: { "max-tokens": 2 },
  })) as { text: string };
  const presented = { voucher: text, subject: { kind: "t3-thread", id: "deployment-agent" } };
  const mark = page.getByText(/(?:From|from) (?:agent|template)$/);
  const shown = async (url: string, status: string) => {
    await page.goto(url);
    await expect(page.getByRole("heading", { level: 2, name: "Original request" })).toBeVisible();
    await expect(page.getByText(status, { exact: true })).toBeVisible();
    await expect(page.getByText("Prepare any deployment").first()).toBeVisible();
    await expect(page.getByText(whollyFromAgent)).toHaveCount(0);
    await expect(mark).toHaveCount(0);
    await expect(page.getByText(/^Started from/)).toHaveCount(0);
  };
  const approved = await submitRequest(request, origin, presented);
  expect(approved.status()).toBe(201);
  await shown((await approved.json())["review-url"], "Approved");

  await page.request.get("/dev/storing?works=false");
  const held = await submitRequest(request, origin, { ...presented, "operator-choice": null });
  await page.request.get("/dev/storing?works=true");
  expect(held.status()).toBe(503);
  const { requests } = (await call(page, "GET", "/api/requests")) as { requests: { id: string }[] };
  await shown(`/requests/${requests[0]?.id}`, "The token is signed but not stored");
});

async function documentRect(element: Locator) {
  return element.evaluate((node) => {
    const { left, top, width, height } = node.getBoundingClientRect();
    return { x: left + window.scrollX, y: top + window.scrollY, width, height };
  });
}

test("a long personal template request ties sources to their fields through editing, saving and deciding", async ({
  request,
}) => {
  const page = carol.page;
  const name = `agent-release-${"long".repeat(17)}`;
  const sourceText = `Started from carol/${name}, revision 1.`;
  const id = await createTemplate(
    page,
    name,
    {
      grants: [
        { name: "merge", value: null, delegable: false },
        { name: "release", value: null, delegable: true },
      ],
    },
    "personal",
  );
  const receipt = await submitRequest(request, origin, {
    template: `carol/${name}`,
    subject: { kind: "t3-thread", id: "release-agent" },
    grants: [
      { name: "merge", value: "wyrd-company/kynes\u200b", delegable: true },
      { name: "report", value: "deployment-report-for-production", delegable: false },
    ],
    directives: ["Notify the operator"],
  });
  expect(receipt.status()).toBe(201);
  const url = (await receipt.json())["review-url"];
  await dave.page.goto(url);
  await expect(dave.page.getByText("Request not found")).toBeVisible();
  await page.goto(url);
  await expect(page.getByText(sourceText)).toBeVisible();
  await expect(page.getByText(whollyFromAgent, { exact: true })).toHaveCount(0);
  await expect(page.getByText(/agent can collect the token and read the terms you signed/)).toBeVisible();
  await expect(page.getByLabel("Label From template", { exact: true })).toHaveValue("Kynes release");
  await expect(page.getByRole("group", { name: "Subject From agent", exact: true }).getByLabel("Id")).toHaveValue(
    "release-agent",
  );
  await expect(page.getByRole("group", { name: "Operator choice From template", exact: true })).toBeVisible();
  await expect(page.getByRole("group", { name: "Time to live From template", exact: true })).toBeVisible();
  const filled = page.getByRole("group", { name: "Grant 1" });
  const suppliedValue = filled.getByLabel("Value From agent", { exact: true });
  await expect(suppliedValue).toHaveValue("wyrd-company/kynes\u200b");
  await expect(filled.getByText("From agent", { exact: true })).toHaveCSS("font-weight", "600");
  await expect(filled.getByText("From agent", { exact: true })).toHaveCSS("border-top-style", "solid");
  await expect(filled.getByLabel("Name From template", { exact: true })).toHaveValue("merge");
  await expect(filled.getByLabel("Delegable From template", { exact: true })).not.toBeChecked();
  await expect(marks(filled, "U+200B")).toBeVisible();
  const blank = page.getByRole("group", { name: "Grant 2" });
  const requiredValue = blank.getByLabel("Value (required)", { exact: true });
  await expect(requiredValue).toHaveValue("");
  await expect(requiredValue).toHaveAttribute("required", "");
  await expect(page.getByRole("group", { name: "Grant 3" }).getByLabel("Name From agent")).toHaveValue("report");
  await expect(page.getByRole("group", { name: "Directive 1" }).getByLabel("Text From template")).toBeVisible();
  await expect(page.getByRole("group", { name: "Directive 2" }).getByLabel("Text From agent")).toBeVisible();
  await fitsAPhone(page);
  await checkView(page, "template-request-pending");

  const viewport = page.viewportSize();
  for (const width of [1280, 390]) {
    await page.setViewportSize({ width, height: 844 });
    await page.reload();
    const plain = page.getByRole("group", { name: "Grant 3" });
    const nameInput = plain.getByRole("combobox", { name: /^Name/ });
    const valueInput = plain.getByRole("textbox", { name: /^Value/ });
    const checkbox = plain.getByRole("checkbox", { name: /^Delegable/ });
    const next = page.getByRole("group", { name: "Directive 1" });
    const layout = () => Promise.all([nameInput, valueInput, checkbox, next].map(documentRect));
    await expect(plain.getByLabel("Value From agent", { exact: true })).toBeVisible();
    if (width === 1280) {
      for (const group of [filled, blank, plain]) {
        const name = await documentRect(group.getByRole("combobox"));
        const value = await documentRect(group.getByRole("textbox"));
        expect(name.y).toBe(value.y);
      }
    }
    const before = await layout();
    await valueInput.press("End");
    await valueInput.press("x");
    await expect(plain.getByLabel("Value", { exact: true })).toHaveValue("deployment-report-for-productionx");
    expect(await layout()).toEqual(before);
    await checkbox.check();
    await expect(plain.getByLabel("Delegable", { exact: true })).toBeChecked();
    expect(await layout()).toEqual(before);
  }
  if (viewport) await page.setViewportSize(viewport);
  await page.reload();

  await page.getByRole("button", { name: "Save as template" }).click();
  await expect(heading(page, "Save as template")).toBeVisible();
  await expect(page.getByText(/^(From agent|From template)$/)).toHaveCount(0);
  await page.getByRole("button", { name: "Back to the request" }).click();
  await expect(suppliedValue).toBeVisible();

  await suppliedValue.fill("wyrd-company/public");
  await expect(suppliedValue).toHaveCount(0);
  await expect(filled.getByLabel("Value", { exact: true })).toHaveValue("wyrd-company/public");
  await expect(filled.getByLabel("Name From template", { exact: true })).toHaveValue("merge");
  await page.getByLabel("Label From template").fill("Release amended by Carol");
  await expect(page.getByLabel("Label From template")).toHaveCount(0);
  await page.getByRole("group", { name: "Subject From agent" }).getByLabel("Id").fill("release-operator");
  await expect(page.getByRole("group", { name: "Subject From agent" })).toHaveCount(0);
  await filled.getByLabel("Delegable From template").check();
  await expect(filled.getByLabel("Delegable From template")).toHaveCount(0);
  await page
    .getByRole("group", { name: "Time to live From template", exact: true })
    .getByRole("radio", { name: "1 hour", exact: true })
    .check();
  await expect(page.getByRole("group", { name: "Time to live From template", exact: true })).toHaveCount(0);
  const directive = page.getByRole("group", { name: "Directive 2" });
  await directive.getByLabel("Text From agent").fill("Notify after deployment");
  await expect(directive.getByLabel("Text From agent")).toHaveCount(0);

  await page.getByRole("button", { name: "Preview", exact: true }).click();
  await expect(requiredValue).toBeFocused();
  await expect(page.getByRole("button", { name: "Approve and sign token" })).toHaveCount(0);
  await blank.getByLabel("Name").fill("");
  await page.getByRole("button", { name: "Preview", exact: true }).click();
  await expect(blank.getByLabel("Name")).toBeFocused();
  await blank.getByLabel("Name").fill("release");
  await call(page, "DELETE", `/api/templates/${id}`);
  await requiredValue.fill("wyrd-company/kynes");
  await page.getByRole("button", { name: "Preview", exact: true }).press("Enter");
  await expect(page.getByRole("heading", { name: "Preview", exact: true })).toBeFocused();
  await expect(page.getByTestId("preview")).toContainText('grant("release", "wyrd-company/kynes")');
  const original = page
    .locator("section")
    .filter({ has: page.getByRole("heading", { name: "Original request", exact: true }) });
  await page.request.get("/dev/storing?works=false");
  try {
    await page.getByRole("button", { name: "Approve and sign token" }).click();
    await expect(page.getByText("The token is signed but not stored")).toBeVisible();
    await expect(original.getByText(sourceText)).toBeVisible();
    await expect(original.getByText("Value from agent", { exact: true })).toBeVisible();
  } finally {
    await page.request.get("/dev/storing?works=true");
  }
  await page.getByRole("button", { name: "Store the token" }).click();
  await expect(heading(page, "Token signed")).toBeVisible();
  await page.goto(url);
  await expect(original.getByText(sourceText)).toBeVisible();
  await expect(original.getByText(whollyFromAgent, { exact: true })).toHaveCount(0);
  const valueGrant = original.getByRole("listitem").filter({ has: page.getByText("merge", { exact: true }) });
  const wholeGrant = original.getByRole("listitem").filter({ has: page.getByText("report", { exact: true }) });
  await expect(valueGrant.getByText("Value from agent", { exact: true })).toBeVisible();
  await expect(wholeGrant.getByText("Grant from agent", { exact: true })).toBeVisible();
  await expect(original.getByRole("listitem").filter({ hasText: "Notify the operator" })).toHaveText(
    "Notify the operator From agent",
  );
  for (const width of [1280, 390]) {
    await page.setViewportSize({ width, height: 844 });
    for (const grant of [valueGrant, wholeGrant]) {
      const mark = await documentRect(grant.getByText(/^(?:Grant|Value) from agent$/));
      const flag = await documentRect(grant.getByText("not delegable", { exact: true }));
      const item = await documentRect(grant);
      expect(mark.y + mark.height).toBeLessThan(flag.y);
      expect(mark.x + mark.width).toBeLessThanOrEqual(item.x + item.width);
    }
    const current = await documentRect(valueGrant);
    const nextGrant = await documentRect(
      original.getByRole("listitem").filter({ has: page.getByText("release", { exact: true }) }),
    );
    expect(nextGrant.y - current.y - current.height).toBeGreaterThanOrEqual(12);
  }
  if (viewport) await page.setViewportSize(viewport);
  await checkView(page, "template-request-decided");
});
