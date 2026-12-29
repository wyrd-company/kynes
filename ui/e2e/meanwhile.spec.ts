import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { type BrowserContext, expect, type Page, test } from "@playwright/test";
import { enroll, newKey, publicKeyLine, submitRequest } from "./agent";
import { checkView } from "./check";
import { call, createTemplate, hold, revise, signedIn, signInAs } from "./session";

// What a view does when something changed since it was loaded: who is signed in, what the service holds, or nothing yet because the answer is
// slow. Each test has its own browser, and operators and templates of its own.

let origin = "";
let erin: { context: BrowserContext; page: Page };
let frank: { context: BrowserContext; page: Page };

test.beforeEach(async ({ browser, baseURL }) => {
  origin = baseURL ?? "";
  erin = await signedIn(browser, origin, "erin");
  frank = await signedIn(browser, origin, "frank");
  // Each has a keypair after the first test.
  for (const [operator, { page }] of Object.entries({ erin, frank })) {
    await page.request.post("/api/key", { headers: { Origin: origin, "Kynes-Operator": operator }, data: {} });
  }
});

test.afterEach(async () => {
  // The other tests run against the same service, and begin with a team that has no templates.
  const { templates } = await call(frank.page, "GET", "/api/templates");
  for (const { id } of templates) await call(frank.page, "DELETE", `/api/templates/${id}`);
  await erin.context.close();
  await frank.context.close();
});

const nav = (page: Page, name: string) => page.getByRole("navigation", { name: "Main" }).getByRole("link", { name });
const heading = (page: Page, name: string) => page.getByRole("heading", { level: 1, name, exact: true });
const unique = (name: string) => `${name}-${Math.random().toString(36).slice(2, 8)}`;

// Who is signed in.

/** Opens each view that can hold something private to erin in a tab of its own, with `secret` in it. */
async function openPrivateViews(secret: string): Promise<Page[]> {
  const { page } = erin;
  const template = await createTemplate(page, secret, { label: secret, grants: [] }, "personal");
  const token = await call(page, "POST", "/api/tokens", { label: secret, subject: { kind: "other", id: secret } });
  const submitted = await submitRequest(page.request, origin, {
    label: secret,
    subject: { kind: "other", id: secret },
  });
  const { id } = await submitted.json();
  await call(page, "POST", `/api/requests/${id}/approve`, { label: secret, subject: { kind: "other", id: secret } });
  const open = async (path: string, prepare?: (tab: Page) => Promise<void>) => {
    const tab = await erin.context.newPage();
    await tab.goto(path);
    await prepare?.(tab);
    await expect.poll(() => holds(tab, secret), `${path} shows it at first`).toBe(true);
    return tab;
  };
  const typed = async (tab: Page) => tab.getByLabel("Label").fill(secret);
  return [
    await open("/templates"),
    await open(`/templates/${template}`),
    await open(`/templates/${template}/edit`),
    await open("/templates/new", typed),
    await open(`/templates/new?token=${token.id}`),
    await open("/tokens"),
    await open("/tokens/new", typed),
    await open(`/tokens/new?template=${template}`),
    await open("/tokens/new", async (tab) => {
      await typed(tab);
      await tab.getByRole("button", { name: "Save as template" }).click();
      await expect(heading(tab, "Save as template")).toBeVisible();
    }),
    await open("/requests?all=true"),
    await open(`/requests/${id}`),
  ];
}

/** Whether the tab has `text` anywhere, in what it shows or in a field. */
const holds = (tab: Page, text: string) =>
  tab.evaluate(
    (text) =>
      document.documentElement.outerHTML.includes(text) ||
      [...document.querySelectorAll("input, textarea")].some((field) =>
        (field as HTMLInputElement).value.includes(text),
      ),
    text,
  );

test("no tab keeps what is private to an operator once another one signs in", async () => {
  const secret = unique("erins-secret");
  const tabs = await openPrivateViews(secret);
  await signInAs(erin.page, "frank");
  for (const tab of tabs) {
    await expect(tab.getByText("Signed in as frank")).toBeVisible();
    expect(await holds(tab, secret), tab.url()).toBe(false);
  }
});

test("going back after another operator has signed in shows what that one may see", async () => {
  const { page } = erin;
  const secret = unique("erins-secret");
  const id = await createTemplate(page, secret, { label: secret }, "personal");
  await page.goto(`/templates/${id}`);
  await page.getByRole("link", { name: "Edit" }).click();
  await expect(page.getByLabel("Label")).toHaveValue(secret);
  await signInAs(await erin.context.newPage(), "frank");
  await expect(page.getByText("Signed in as frank")).toBeVisible();
  await page.goBack();
  await expect(page).toHaveURL(new RegExp(`/templates/${id}$`));
  await expect(page.getByText("Template not found")).toBeVisible();
  expect(await holds(page, secret)).toBe(false);
});

test("every tab is left empty at once when the operator signs out, also when the service does not answer", async () => {
  const secret = unique("erins-secret");
  const tabs = await openPrivateViews(secret);
  // Each tab says itself when it is rid of it. From outside it cannot be asked while it waits for the page it goes to.
  let left = tabs.length;
  for (const tab of tabs) {
    await tab.exposeFunction("isRid", () => {
      left -= 1;
    });
    await tab.evaluate((secret) => {
      const observer = new MutationObserver(() => {
        const fields = [...document.querySelectorAll("input, textarea")] as HTMLInputElement[];
        if (document.documentElement.outerHTML.includes(secret) || fields.some(({ value }) => value.includes(secret)))
          return;
        observer.disconnect();
        (window as unknown as { isRid: () => void }).isRid();
      });
      observer.observe(document, { subtree: true, childList: true, characterData: true });
    }, secret);
  }
  // Nothing but the sign-out gets an answer from here on.
  const release = await hold(erin.context, /\/(api\/|sign-in$|$)/);
  // The click would wait for the page it goes to, which is held.
  await erin.page.getByRole("button", { name: "Sign out" }).click({ noWaitAfter: true });
  await expect.poll(() => left, { timeout: 2000 }).toBe(0);
  await release();
  for (const tab of tabs) await expect(tab).toHaveURL(/\/sign-in$/);
});

test("a tab that heard nothing of the change looks who is signed in when it is used again", async () => {
  const secret = unique("erins-secret");
  const { page } = erin;
  await page.goto("/templates/new");
  await page.getByLabel("Label").fill(secret);
  await becomeFrank(erin.context);
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(page.getByText("Signed in as frank")).toBeVisible();
  expect(await holds(page, secret)).toBe(false);
});

/** Gives the browser frank's session without any tab hearing of it. */
const becomeFrank = (context: BrowserContext) =>
  context.request.get("/dev/sign-in?operator=frank", { maxRedirects: 0 });

test("nothing is signed for another operator than the one the page is for", async () => {
  const { page, context } = erin;
  const label = unique("for-erin");
  await page.goto("/tokens/new");
  await page.getByLabel("Label").fill(label);
  await page.getByLabel("Id").fill("x");
  await page.getByRole("button", { name: "Preview" }).click();
  await expect(page.getByTestId("preview")).toContainText('issuer("erin")');
  await becomeFrank(context);
  await page.getByRole("button", { name: "Sign token" }).click();
  await expect(page.getByText("Signed in as frank")).toBeVisible();
  const { tokens } = await call(frank.page, "GET", "/api/tokens?state=all");
  expect(tokens.filter((token: { label: string }) => token.label === label)).toEqual([]);
});

test("nothing is saved for another operator than the one the page is for", async () => {
  const { page, context } = erin;
  const id = await createTemplate(page, unique("shared"));
  await page.goto(`/templates/${id}/edit`);
  await page.getByLabel("Label").fill("Erin's");
  await becomeFrank(context);
  await page.getByRole("button", { name: "Save as revision 2" }).click();
  await expect(page.getByText("Signed in as frank")).toBeVisible();
  expect((await call(frank.page, "GET", `/api/templates/${id}`)).revision).toBe(1);
});

/** Return Erin's real session check after the browser has accepted Frank's cookie. */
async function refusesAfterSessionCheck(path: string, click: () => Promise<void>, draft: string, method = "POST") {
  const { page, context } = erin;
  await page.route(
    "**/api/me",
    async (route) => {
      const checked = await route.fetch();
      expect(await checked.json()).toMatchObject({ operator: "erin" });
      expect((await becomeFrank(context)).status()).toBe(303);
      await route.fulfill({ response: checked });
    },
    { times: 1 },
  );

  const changed = page.waitForResponse(
    (response) => new URL(response.url()).pathname === path && response.request().method() === method,
  );
  await click();
  const refused = await changed;
  expect(await refused.request().headerValue("kynes-operator")).toBe("erin");
  expect(refused.status()).toBe(412);
  await expect(page.getByText("Signed in as frank")).toBeVisible();
  expect(await holds(page, draft)).toBe(false);
}

test("signing is refused when the session changes after the page's check", async () => {
  const { page } = erin;
  const draft = unique("for-erin");
  await page.goto("/tokens/new");
  await page.getByLabel("Label").fill(draft);
  await page.getByLabel("Id").fill("x");
  await page.getByRole("button", { name: "Preview" }).click();
  await expect(page.getByTestId("preview")).toContainText('issuer("erin")');

  await refusesAfterSessionCheck("/api/tokens", () => page.getByRole("button", { name: "Sign token" }).click(), draft);
  const { tokens } = await call(frank.page, "GET", "/api/tokens?state=all");
  expect(tokens).not.toContainEqual(expect.objectContaining({ label: draft }));
});

test("approval is refused when the session changes after the page's check", async () => {
  const { page } = erin;
  const draft = unique("for-erin");
  const submitted = await submitRequest(page.request, origin, {
    label: "Review this request",
    subject: { kind: "other", id: "x" },
  });
  expect(submitted.status()).toBe(201);
  const { id } = await submitted.json();
  await page.goto(`/requests/${id}`);
  await page.getByLabel("Label").fill(draft);
  await page.getByRole("button", { name: "Preview" }).click();
  await expect(page.getByTestId("preview")).toContainText('issuer("erin")');

  await refusesAfterSessionCheck(
    `/api/requests/${id}/approve`,
    () => page.getByRole("button", { name: "Approve and sign token" }).click(),
    draft,
  );
  expect(await call(frank.page, "GET", `/api/requests/${id}`)).toMatchObject({ status: "pending" });
  const { tokens } = await call(frank.page, "GET", "/api/tokens?state=all");
  expect(tokens).not.toContainEqual(expect.objectContaining({ label: draft }));
  // Retire the fixture after verifying the refusal, so later tests begin with an empty pending list.
  await call(frank.page, "POST", `/api/requests/${id}/deny`);
});

test("a template revision is refused when the session changes after the page's check", async () => {
  const { page } = erin;
  const draft = unique("for-erin");
  const id = await createTemplate(page, unique("shared"));
  await page.goto(`/templates/${id}/edit`);
  await page.getByLabel("Label").fill(draft);

  await refusesAfterSessionCheck(
    `/api/templates/${id}/revisions`,
    () => page.getByRole("button", { name: "Save as revision 2" }).click(),
    draft,
  );
  expect(await call(frank.page, "GET", `/api/templates/${id}`)).toMatchObject({ revision: 1, label: "Kynes release" });
});

test("no change to the clients is made when the session changes after the page's check", async () => {
  const { page } = erin;
  const [pending, approved] = [newKey(), newKey()];
  const waiting = await (await enroll(page.request, origin, pending, unique("waiting"))).json();
  const trusted = await (await enroll(page.request, origin, approved)).json();
  const name = unique("trusted");
  await call(page, "POST", `/api/client-keys/${trusted.id}/approve`, { label: name });
  const caKey = newKey();
  const server = createServer((_, answer) => answer.end(publicKeyLine(caKey)));
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address() as AddressInfo;
  const ca = await call(page, "POST", "/api/client-cas", { label: unique("ca"), url: `http://127.0.0.1:${port}/ca` });

  const trust = async () => [
    await call(frank.page, "GET", "/api/client-cas"),
    await call(frank.page, "GET", "/api/client-keys"),
  ];
  const before = await trust();
  const draft = unique("for-erin");
  const waitingItem = page.getByRole("list", { name: "Pending keys" }).getByRole("listitem", { name: waiting.label });
  const caItem = page.getByRole("list", { name: "Trusted CAs" }).getByRole("listitem", { name: ca.label });
  const confirm = (name: string) => page.getByRole("alertdialog").getByRole("button", { name }).click();
  const changes: [string, string, () => Promise<void>][] = [
    [
      "POST",
      `/api/client-keys/${waiting.id}/approve`,
      async () => {
        await waitingItem.getByLabel("Label").fill(draft);
        await waitingItem.getByRole("button", { name: "Approve" }).click();
      },
    ],
    [
      "POST",
      `/api/client-keys/${waiting.id}/reject`,
      async () => {
        await waitingItem.getByRole("button", { name: "Reject" }).click();
        await confirm("Reject key");
      },
    ],
    [
      "POST",
      `/api/client-keys/${trusted.id}/revoke`,
      async () => {
        const item = page.getByRole("list", { name: "Approved keys" }).getByRole("listitem", { name });
        await item.getByRole("button", { name: "Revoke" }).click();
        await confirm("Revoke key");
      },
    ],
    ["POST", `/api/client-cas/${ca.id}/refresh`, () => caItem.getByRole("button", { name: "Refresh" }).click()],
    [
      "DELETE",
      `/api/client-cas/${ca.id}`,
      async () => {
        await caItem.getByRole("button", { name: "Remove" }).click();
        await confirm("Remove CA");
      },
    ],
    [
      "POST",
      "/api/client-cas",
      async () => {
        await page.getByRole("link", { name: "Add CA" }).click();
        await page.getByLabel("Label", { exact: true }).fill(draft);
        await page.getByLabel("OpenSSH public key").fill(publicKeyLine(newKey()));
        await page.getByRole("button", { name: "Add CA" }).click();
      },
    ],
  ];
  for (const [method, path, act] of changes) {
    await signInAs(page, "erin");
    await nav(page, "Clients").click();
    await expect(waitingItem).toBeVisible();
    await expect(caItem).toBeVisible();
    await refusesAfterSessionCheck(path, act, draft, method);
    expect(await trust(), `${method} ${path}`).toEqual(before);
  }

  server.close();
  await call(frank.page, "DELETE", `/api/client-cas/${ca.id}`);
  await call(frank.page, "POST", `/api/client-keys/${waiting.id}/reject`);
  await call(frank.page, "POST", `/api/client-keys/${trusted.id}/revoke`);
});

test("what was written stays when the same operator signs in again in another tab", async () => {
  const { page, context } = erin;
  await page.goto("/templates/new");
  await page.getByLabel("Label").fill("Kept");
  const other = await context.newPage();
  await signInAs(other, "erin");
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await page.waitForTimeout(300);
  await expect(page.getByLabel("Label")).toHaveValue("Kept");
});

// What the service holds.

test("restoring from a page that is out of date shows what it changes in the revision it replaces", async () => {
  const { page } = erin;
  const id = await createTemplate(page, unique("restored"));
  await revise(page, id, 1, { label: "Second" });
  await page.goto(`/templates/${id}`);
  await expect(page.getByRole("heading", { name: "Revision 2" })).toBeVisible();
  await revise(frank.page, id, 2, { label: "Third, which erin has not seen", directives: [] });
  await page.getByRole("link", { name: "Restore revision 1" }).click();
  const changes = page
    .locator("section")
    .filter({ has: page.getByRole("heading", { name: "What this changes in revision 3" }) });
  await expect(changes).toContainText("Saved by frank on");
  await expect(changes).toContainText("BeforeThird, which erin has not seenAfterKynes release");
  await expect(changes).toContainText("AddedDo not merge until CI is green");
  await checkView(page, "template-restore-out-of-date");
  // It follows what is written, and comes before the button that saves it.
  await page.getByLabel("Label").fill("Restored and changed");
  await expect(changes).toContainText("AfterRestored and changed");
  const [above, save] = [
    await changes.boundingBox(),
    await page.getByRole("button", { name: "Save as revision 4" }).boundingBox(),
  ];
  expect((above?.y ?? Infinity) + (above?.height ?? 0)).toBeLessThanOrEqual(save?.y ?? 0);
});

test("a template whose first answer was lost is not said to be in use", async () => {
  const { page } = erin;
  const name = unique("created-once");
  await page.goto("/templates/new");
  await page.getByLabel("Name").first().fill(name);
  await page.getByLabel("Label").fill("Once");
  await page.route("**/api/templates", async (route) => {
    if (route.request().method() !== "POST") return route.continue();
    await route.fetch();
    await route.abort();
  });
  await page.getByRole("button", { name: "Save template" }).click();
  await expect(page.getByText("Kynes could not be reached.")).toBeVisible();
  await page.unroute("**/api/templates");
  await page.getByRole("button", { name: "Save template" }).click();
  await expect(heading(page, `erin/${name}`)).toBeVisible();
  await expect(page.getByText(`The template erin/${name} already holds what you wrote.`)).toBeVisible();
});

// Slow answers.

test("a template cannot be changed while it is saved and while a conflict is looked up", async () => {
  const { page } = erin;
  const id = await createTemplate(page, unique("slow"));
  await page.goto(`/templates/${id}/edit`);
  const label = page.getByLabel("Label");
  const locked = async () => {
    for (const control of [
      label,
      page.getByRole("button", { name: "Add grant" }),
      page.getByRole("radio", { name: "8 hours" }).first(),
    ])
      await expect(control).toBeDisabled();
    await label.click({ force: true });
    await page.keyboard.type("lost");
  };
  await label.fill("Mine");
  await revise(frank.page, id, 1, { label: "Theirs" });
  const saved = await hold(page, /\/revisions$/, (method) => method === "POST");
  await page.getByRole("button", { name: "Save as revision 2" }).click();
  await expect(page.getByRole("button", { name: "Saving…" })).toBeVisible();
  await locked();
  await checkView(page, "template-saving");
  // The save is answered with a conflict, and what frank changed is slow to come.
  const lookedUp = await hold(page, /\/api\/templates\/[0-9a-f]+\/revisions$/, (method) => method === "GET");
  await saved();
  await page.waitForTimeout(300);
  await locked();
  await lookedUp();
  await expect(page.getByText("Your changes are not saved")).toBeVisible();
  await expect(label).toHaveValue("Mine");
  await expect(label).toBeEnabled();
});

test("a token form cannot be changed while it is signed", async () => {
  const { page } = erin;
  await page.goto("/tokens/new");
  await page.getByLabel("Label").fill("Signed as it was");
  await page.getByLabel("Id").fill("x");
  await page.getByRole("button", { name: "Preview" }).click();
  const signed = await hold(page, /\/api\/tokens$/, (method) => method === "POST");
  await page.getByRole("button", { name: "Sign token" }).click();
  await expect(page.getByRole("button", { name: "Signing…" })).toBeVisible();
  await expect(page.getByLabel("Label")).toBeDisabled();
  await expect(page.getByRole("button", { name: "Save as template" })).toBeDisabled();
  await signed();
  await expect(heading(page, "Token signed")).toBeVisible();
});

test("a preview that comes after the form was changed is not one to sign from", async () => {
  const { page } = erin;
  await page.goto("/tokens/new");
  await page.getByLabel("Label").fill("Previewed");
  await page.getByLabel("Id").fill("x");
  const previewed = await hold(page, /\/api\/tokens\/preview$/);
  await page.getByRole("button", { name: "Preview" }).click();
  await page.getByLabel("Label").fill("Changed since");
  await previewed();
  await expect(page.getByText("You changed the form since the preview.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Sign token" })).toHaveCount(0);
});

test("a token that is signed, or not, after the operator has gone elsewhere is told of", async () => {
  const { page } = erin;
  await nav(page, "New token").click();
  await page.getByLabel("Label").fill("Left behind");
  await page.getByLabel("Id").fill("x");
  await page.getByRole("button", { name: "Preview" }).click();
  const answered = await hold(page, /\/api\/tokens$/, (method) => method === "POST");
  await page.getByRole("button", { name: "Sign token" }).click();
  await expect(page.getByRole("button", { name: "Signing…" })).toBeVisible();
  await nav(page, "Settings").click();
  await expect(heading(page, "Settings")).toBeVisible();
  await answered();
  await expect(page.getByText("The token you left is signed. It is in your tokens.")).toBeVisible();
  // The key store cannot be reached, and it takes a while to say so.
  await nav(page, "New token").click();
  await page.getByLabel("Label").fill("Fails behind");
  await page.getByLabel("Id").fill("x");
  await page.getByRole("button", { name: "Preview" }).click();
  await page.route(/\/api\/tokens$/, async (route) => {
    if (route.request().method() !== "POST") return route.continue();
    await new Promise((resolve) => setTimeout(resolve, 400));
    await route.fulfill({ status: 503, json: { code: "custody-unavailable", message: "Not now." } });
  });
  await page.getByRole("button", { name: "Sign token" }).click();
  await nav(page, "Settings").click();
  await expect(page.getByText(/^The token you left was not signed\. Kynes cannot reach its key store/)).toBeVisible();
});

test("a save that ends after the operator has gone elsewhere does not take them back", async () => {
  const { page } = erin;
  const id = await createTemplate(page, unique("left"));
  await page.goto(`/templates/${id}/edit`);
  await page.getByLabel("Label").fill("Saved on the way out");
  const saved = await hold(page, /\/revisions$/, (method) => method === "POST");
  await page.getByRole("button", { name: "Save as revision 2" }).click();
  await nav(page, "Settings").click();
  await expect(heading(page, "Settings")).toBeVisible();
  await saved();
  await expect(page.getByText(/^Saved revision 2 of/)).toBeVisible();
  await page.waitForTimeout(200);
  await expect(page).toHaveURL(/\/settings$/);
});

test("a save that is refused after the operator has gone elsewhere is told of, also when the reason cannot be read", async () => {
  const { page } = erin;
  const id = await createTemplate(page, unique("refused"));
  for (const readable of [true, false]) {
    await page.goto(`/templates/${id}/edit`);
    await page.getByLabel("Label").fill("Refused on the way out");
    const { revision } = await call(page, "GET", `/api/templates/${id}`);
    await revise(frank.page, id, revision, { label: `Theirs, after ${revision}` });
    const saved = await hold(page, /\/revisions$/, (method) => method === "POST");
    await page.getByRole("button", { name: /^Save as revision/ }).click();
    await nav(page, "Settings").click();
    await expect(heading(page, "Settings")).toBeVisible();
    if (!readable)
      await page.route(/\/revisions$/, (route) =>
        route.request().method() === "GET"
          ? route.fulfill({ status: 400, json: { code: "bad-request", message: "Not now." } })
          : route.fallback(),
      );
    await saved();
    await expect(page.getByText(/^What you wrote for the template you left was not saved\./)).toBeVisible();
    await expect(page).toHaveURL(/\/settings$/);
  }
});

test("a field that is refused gets the focus once the form is open again", async () => {
  const { page } = erin;
  const name = unique("taken");
  await createTemplate(page, name);
  await page.goto("/templates/new");
  await page.getByLabel("Name").first().fill(name);
  await page.getByLabel("Label").fill("Second of this name");
  await page.getByRole("radio", { name: "Team" }).click();
  const looked = await hold(page, /\/api\/templates$/, (method) => method === "GET");
  await page.getByRole("button", { name: "Save template" }).click();
  await expect(page.getByRole("button", { name: "Saving…" })).toBeVisible();
  await page.waitForTimeout(200);
  await looked();
  await expect(page.getByText(`There is already a team template named ${name}.`)).toBeVisible();
  await expect(page.getByLabel("Name").first()).toBeFocused();
});

test("deleting waits for the revisions there are now, and says when it cannot read them", async () => {
  const { page } = erin;
  const id = await createTemplate(page, unique("counted"));
  await page.goto(`/templates/${id}`);
  await expect(page.getByRole("heading", { name: "Revision 1" })).toBeVisible();
  await revise(frank.page, id, 1, { label: "Second" });
  const read = await hold(page, /\/api\/templates\/[0-9a-f]+\/revisions$/);
  await page.getByRole("button", { name: "Delete" }).click();
  const dialog = page.getByRole("alertdialog");
  const confirm = dialog.getByRole("button", { name: "Delete template" });
  await expect(dialog).toContainText("Reading its revisions");
  await expect(dialog).not.toContainText("only revision");
  await expect(confirm).toBeDisabled();
  await expect(dialog.getByRole("button", { name: "Cancel" })).toBeFocused();
  await checkView(page, "template-delete-reading");
  await read();
  await expect(dialog).toContainText("its 2 revisions for every operator. The latest is revision 2, saved by frank.");
  await expect(confirm).toBeEnabled();
  await page.keyboard.press("Escape");

  // Asked again, it reads again.
  await revise(frank.page, id, 2, { label: "Third" });
  await page.route(/\/revisions$/, (route) =>
    route.fulfill({ status: 400, json: { code: "bad-request", message: "Not now." } }),
  );
  await page.getByRole("button", { name: "Delete" }).click();
  await expect(dialog).toContainText("Its revisions could not be read. Not now.");
  await checkView(page, "template-delete-unread");
  await expect(confirm).toBeDisabled();
  await page.unroute(/\/revisions$/);
  await dialog.getByRole("button", { name: "Try again" }).click();
  await expect(dialog).toContainText("its 3 revisions");
  await confirm.click();
  await expect(page).toHaveURL(/\/templates$/);
});

// Where one is, and by keyboard.

test("an arrow key chooses at a single tap", async () => {
  const { page } = erin;
  await page.goto("/templates/new");
  const ttl = page.getByRole("group", { name: "Time to live" });
  await ttl.getByRole("radio", { name: "24 hours" }).focus();
  for (const [key, chosen] of [
    ["ArrowLeft", "8 hours"],
    ["ArrowUp", "1 hour"],
    ["ArrowLeft", "No expiry"],
    ["ArrowRight", "1 hour"],
    ["ArrowDown", "8 hours"],
  ]) {
    await page.keyboard.press(key);
    await expect(ttl.getByRole("radio", { checked: true })).toHaveAccessibleName(chosen);
    await expect(ttl.getByRole("radio", { name: chosen, exact: true })).toBeFocused();
  }
  await page.getByRole("radio", { name: "Personal" }).focus();
  await page.keyboard.press("ArrowDown");
  await expect(page.getByRole("radio", { name: "Team" })).toBeChecked();
});

test("the navigation says where one is, whatever the view was opened with", async () => {
  const { page } = erin;
  const id = await createTemplate(page, unique("current"));
  for (const [path, name] of [
    [`/tokens/new?template=${id}`, "New token"],
    ["/tokens?all=true", "Tokens"],
    ["/requests?all=true", "Requests"],
    [`/templates/${id}/edit?from=1`, "Templates"],
  ]) {
    await page.goto(path);
    await expect(nav(page, name).first()).toHaveAttribute("aria-current", "page");
    await expect(page.getByRole("navigation", { name: "Main" }).locator("[aria-current=page]")).toHaveCount(1);
  }
});
