import { expect, type Page, test } from "@playwright/test";
import { submitRequest } from "./agent";
import { checkView, marks } from "./check";

// One operator's story through every view, in order: the service keeps its state between the tests.
test.describe.configure({ mode: "serial" });

const OPERATOR = "boblangley";
let signedToken = "";

/** Starts a session the way the sign-in callback does, through the development service's own route. */
async function signIn(page: Page) {
  await page.goto(`/dev/sign-in?operator=${OPERATOR}`);
}

async function clipboard(page: Page): Promise<string> {
  return page.evaluate(() => navigator.clipboard.readText());
}

/** The time `hours` from now, as the interface shows it in the browser's time zone. */
function localDate(hours: number): string {
  return new Intl.DateTimeFormat("en-US", { timeZone: "America/Los_Angeles", month: "short", day: "numeric" }).format(
    new Date(Date.now() + hours * 3_600_000),
  );
}

async function assertThemedMark(page: Page, selector: string) {
  const img = page.locator(selector);
  await page.emulateMedia({ colorScheme: "light" });
  await expect
    .poll(() => img.evaluate((el: HTMLImageElement) => el.currentSrc))
    .toMatch(/\/assets\/logo-(?!dark-)[^/]+\.svg$/);
  await expect(img).toHaveJSProperty("complete", true);
  await expect(img).not.toHaveJSProperty("naturalWidth", 0);

  await page.emulateMedia({ colorScheme: "dark" });
  await expect
    .poll(() => img.evaluate((el: HTMLImageElement) => el.currentSrc))
    .toMatch(/\/assets\/logo-dark-[^/]+\.svg$/);
  await expect(img).toHaveJSProperty("complete", true);
  await expect(img).not.toHaveJSProperty("naturalWidth", 0);

  await page.emulateMedia({ colorScheme: "light" });
}

test("a visitor without a session is sent to sign in, and a refused sign-in says why", async ({ page }) => {
  await page.goto("/tokens");
  await expect(page).toHaveURL(/\/sign-in$/);
  await expect(page.getByRole("heading", { level: 1, name: "Sign in" })).toBeVisible();
  await expect(page.getByRole("link", { name: "Sign in" })).toHaveAttribute("href", "/auth/login");
  await assertThemedMark(page, "main picture img");
  const signInIssueLink = page.getByRole("link", { name: "Report an issue" });
  await expect(signInIssueLink).toHaveAttribute("href", "https://github.com/wyrd-company/kynes/issues/new");
  await expect(signInIssueLink).toHaveAttribute("target", "_blank");
  await expect(signInIssueLink).toHaveAttribute("rel", "noopener noreferrer");
  await checkView(page, "sign-in");

  await page.goto("/sign-in?refused=missing-claim&claim=kynes_operator");
  await expect(page.getByRole("alert")).toContainText("Your account has no kynes_operator claim");
  // Anyone can write such a link: the claim is plain text, and its hidden characters show.
  await page.goto("/sign-in?refused=invalid-handle&claim=%3Cb%3E%E2%80%AEevil");
  await expect(page.getByRole("alert")).toContainText("Your <b>\u202Eevil claim is not a handle");
  await expect(marks(page.getByRole("alert"), "U+202E").first()).toBeVisible();
  await page.goto("/sign-in?refused=missing-claim&claim=operator");
  await expect(page.getByRole("alert")).toContainText("Your account has no operator claim");
  await expect(page.getByRole("link", { name: "Sign in again" })).toHaveAttribute("href", "/auth/login");
  await checkView(page, "sign-in-refused");
});

test("an operator creates their keypair", async ({ page, request }) => {
  await signIn(page);
  await expect(page).toHaveURL(/\/tokens$/);
  await expect(page.getByRole("heading", { name: "No live tokens" })).toBeVisible();
  await expect(page.getByText(`Signed in as ${OPERATOR}`)).toBeVisible();
  await assertThemedMark(page, "header picture img");
  const footerIssueLink = page.getByRole("contentinfo").getByRole("link", { name: "Report an issue" });
  await expect(footerIssueLink).toHaveAttribute("href", "https://github.com/wyrd-company/kynes/issues/new");
  await expect(footerIssueLink).toHaveAttribute("target", "_blank");
  await expect(footerIssueLink).toHaveAttribute("rel", "noopener noreferrer");
  await page.keyboard.press("Tab");
  await expect(page.getByRole("link", { name: "Skip to content" })).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(page.getByRole("link", { name: "Kynes" })).toBeFocused();
  await checkView(page, "tokens-first-use");

  await page.getByRole("navigation", { name: "Main" }).getByRole("link", { name: "Key" }).click();
  await expect(page.getByRole("heading", { name: "You have no signing key yet" })).toBeVisible();
  await checkView(page, "key-none");

  await page.getByRole("button", { name: "Create keypair" }).click();
  const shown = page.getByTestId("public-key");
  await expect(shown).toHaveText(/^ed25519\/[0-9a-f]{64}$/);
  const published = await (await request.get(`/api/public/operators/${OPERATOR}`)).json();
  await expect(shown).toHaveText(published["public-key"]);
  await page.getByRole("button", { name: "Copy public key" }).click();
  expect(await clipboard(page)).toBe(published["public-key"]);
  await checkView(page, "key");
});

test("an operator edits the grant names", async ({ page }) => {
  await signIn(page);
  await page.getByRole("navigation", { name: "Main" }).getByRole("link", { name: "Settings" }).click();
  const names = page.getByRole("list", { name: "Grant names" });
  await expect(names.getByRole("listitem")).toHaveText(["merge", "release"]);

  const field = page.getByLabel("Add a name");
  await field.fill("Deploy Now");
  await page.getByRole("button", { name: "Add", exact: true }).click();
  await expect(field).toHaveAttribute("aria-invalid", "true");
  await expect(page.getByText("A grant name uses lower-case letters")).toBeVisible();

  await field.fill("deploy");
  await page.getByRole("button", { name: "Add", exact: true }).click();
  await expect(page.getByText("Unsaved changes")).toBeVisible();
  await checkView(page, "settings-unsaved");
  await page.getByRole("button", { name: "Save grant names" }).click();
  await expect(page.getByText("Saved the grant names.")).toBeVisible();

  await page.reload();
  await expect(names.getByRole("listitem")).toHaveText(["merge", "release", "deploy"]);
  await checkView(page, "settings");
});

test("a request the service rejects shows the field and the reason beside it", async ({ page }) => {
  await signIn(page);
  await page.goto("/tokens/new");

  // Leaving an empty label says what is missing there and then.
  await page.getByLabel("Label").focus();
  await page.getByLabel("Id").focus();
  await expect(page.getByText("Give the token a label")).toBeVisible();

  await page.getByLabel("Label").fill("Twice");
  await page.getByLabel("Id").fill("thread-twice");
  const first = page.getByRole("group", { name: "Grant 1" });
  await first.getByLabel("Name").fill("merge");
  await first.getByLabel("Value").fill("wyrd-company/kynes");
  await page.getByRole("button", { name: "Add grant" }).click();
  const second = page.getByRole("group", { name: "Grant 2" });
  await second.getByLabel("Name").fill("merge");
  await second.getByLabel("Value").fill("wyrd-company/kynes");
  await page.getByRole("button", { name: "Preview" }).click();

  // The service refuses the repeated grant, and the interface puts its reason by the second grant's name.
  const name = second.getByLabel("Name");
  await expect(name).toHaveAttribute("aria-invalid", "true");
  await expect(name).toBeFocused();
  await expect(second.getByText("The same grant is given twice.")).toBeVisible();
  await expect(page.getByTestId("preview")).toHaveCount(0);
  await checkView(page, "new-token-rejected");
});

test("pasting what `kynes whoami` prints sets the subject's kind and keeps the id", async ({ page }) => {
  await signIn(page);
  await page.getByRole("navigation", { name: "Main" }).getByRole("link", { name: "New token" }).click();
  const kind = page.getByRole("combobox", { name: "Kind" });
  await page.getByLabel("Id").fill("dagu-workflow:nightly");
  await expect(kind).toHaveText("Dagu workflow");
  await expect(page.getByLabel("Id")).toHaveValue("nightly");
  await page.getByLabel("Id").fill("t3-thread:thread:delegated-task:abc");
  await expect(kind).toHaveText("T3 Code thread");
  await expect(page.getByLabel("Id")).toHaveValue("thread:delegated-task:abc");
  await expect(page.getByText("You can paste what kynes whoami prints.")).toBeVisible();
});

test("an operator creates the acceptance scenario's token, preview included", async ({ page }) => {
  await signIn(page);
  await page.getByRole("navigation", { name: "Main" }).getByRole("link", { name: "New token" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "New token" })).toBeVisible();
  await checkView(page, "new-token-empty");

  await page.getByLabel("Label").fill("Kynes release night");
  await expect(page.getByRole("combobox", { name: "Kind" })).toHaveText("T3 Code thread");
  await page.getByLabel("Id").fill("lead-thread");
  await page.getByLabel("Include the operator choice").check();
  await page.getByLabel("Delegable").first().check();

  const merge = page.getByRole("group", { name: "Grant 1" });
  await merge.getByLabel("Name").fill("merge");
  await merge.getByLabel("Value").fill("wyrd-company/kynes");
  await merge.getByLabel("Delegable").check();
  await page.getByRole("button", { name: "Add grant" }).click();
  const release = page.getByRole("group", { name: "Grant 2" });
  await release.getByLabel("Name").fill("release");
  await release.getByLabel("Value").fill("wyrd-company/kynes");
  await page.getByRole("button", { name: "Add directive" }).click();
  await page.getByRole("group", { name: "Directive 1" }).getByLabel("Text").fill("Do not merge until CI is green");

  // The time to live starts at 24 hours and shows the expiry in local time; the other choices are there.
  const ttl = page.getByRole("group", { name: "Time to live" });
  await expect(ttl.getByRole("radio", { name: "24 hours" })).toBeChecked();
  for (const choice of ["1 hour", "8 hours", "7 days", "Until a date", "No expiry"])
    await expect(ttl.getByRole("radio", { name: choice })).toBeVisible();
  await expect(ttl).toContainText(new RegExp(`Expires .*${localDate(24)}.*P[SD]T if you sign it now`));
  await ttl.getByRole("radio", { name: "Until a date" }).click();
  await expect(ttl.getByLabel("Expires at (your local time)")).toHaveAttribute("type", "datetime-local");
  await ttl.getByRole("radio", { name: "No expiry" }).click();
  await expect(ttl).toContainText("The token never expires.");
  await ttl.getByRole("radio", { name: "24 hours" }).click();

  await page.getByRole("button", { name: "Preview" }).click();
  const preview = page.getByTestId("preview");
  for (const line of [
    'label("Kynes release night");',
    `issuer("${OPERATOR}");`,
    'subject("t3-thread", "lead-thread");',
    `grant("operator", "${OPERATOR}");`,
    'grant("merge", "wyrd-company/kynes");',
    'grant("release", "wyrd-company/kynes");',
    'directive("Do not merge until CI is green");',
  ])
    await expect(preview).toContainText(line);
  await expect(page.getByRole("heading", { name: "Preview" })).toBeFocused();
  await checkView(page, "new-token-preview");

  await page.getByRole("button", { name: "Sign token" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Token signed" })).toBeVisible();
  signedToken = (await page.getByTestId("signed-token").textContent()) ?? "";
  expect(signedToken).toMatch(new RegExp(`^kynes\\.${OPERATOR}\\.[A-Za-z0-9_=-]+$`));
  await page.getByRole("button", { name: "Copy token" }).click();
  expect(await clipboard(page)).toBe(signedToken);
  await checkView(page, "new-token-signed");
});

test("the token is in the live list, copies from it, and leaves it when revoked", async ({ page }) => {
  await signIn(page);
  const live = page.getByRole("list", { name: "Live tokens" });
  const item = live.getByRole("listitem").filter({ has: page.getByRole("heading", { name: "Kynes release night" }) });
  await expect(item).toContainText("T3 Code thread: lead-thread");
  await expect(item).toContainText(`operator = ${OPERATOR}delegable`);
  await expect(item).toContainText("merge = wyrd-company/kynesdelegable");
  await expect(item).toContainText("release = wyrd-company/kynesnot delegable");
  await expect(item).toContainText("Do not merge until CI is green");
  await expect(item).toContainText(/Expires in (23|24) hours/);
  await checkView(page, "tokens");

  await item.getByRole("button", { name: "Copy token" }).click();
  expect(await clipboard(page)).toBe(signedToken);

  // By keyboard: the dialog takes the focus on its cancel, and Escape returns it to the button that opened it.
  const revoke = item.getByRole("button", { name: "Revoke" });
  await revoke.focus();
  await page.keyboard.press("Enter");
  const dialog = page.getByRole("alertdialog");
  await expect(dialog.getByRole("button", { name: "Cancel" })).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(revoke).toBeFocused();

  // The list is the service's, and other tests revoke tokens too.
  const revoked = async () => (await (await page.request.get("/api/public/revocations")).json()).revoked;
  const before: string[] = await revoked();
  await revoke.click();
  await expect(dialog).toContainText("Revoke Kynes release night?");
  await expect(dialog.getByRole("button", { name: "Cancel" })).toBeFocused();
  await checkView(page, "tokens-revoke");
  await dialog.getByRole("button", { name: "Revoke token" }).click();

  await expect(page.getByRole("heading", { name: "Kynes release night" })).toHaveCount(0);
  await expect(page.getByRole("heading", { name: "No live tokens" })).toBeVisible();
  expect((await revoked()).filter((id: string) => !before.includes(id))).toHaveLength(1);

  await page.getByLabel("Show expired and revoked tokens").click();
  await expect(page).toHaveURL(/all=true/);
  const all = page.getByRole("list", { name: "All tokens" });
  await expect(all.getByRole("listitem").filter({ hasText: "Kynes release night" })).toContainText("Revoked");
  await checkView(page, "tokens-all");
});

test("characters that would be invisible show as marks", async ({ page, baseURL }) => {
  await signIn(page);
  await page.goto("/tokens/new");
  await page.getByLabel("Label").fill("invoice\u202Etxt.exe");
  await expect(marks(page.getByText("This holds characters you cannot see"), "U+202E")).toBeVisible();
  await page.getByLabel("Id").fill("other-thread");
  const grant = page.getByRole("group", { name: "Grant 1" });
  await grant.getByLabel("Name").fill("deploy");
  await grant.getByLabel("Value").fill("staging\u200B");
  await page.getByRole("button", { name: "Preview" }).click();

  const preview = page.getByTestId("preview");
  for (const mark of ["U+202E", "U+200B"]) await expect(marks(preview, mark)).toBeVisible();
  await checkView(page, "new-token-hidden-characters");
  await page.getByRole("button", { name: "Sign token" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Token signed" })).toBeVisible();

  // A text area turns a carriage return into a line feed, so a token holding one is signed through the HTTP interface, as
  // another client could sign it.
  const signed = await page.request.post("/api/tokens", {
    headers: { Origin: baseURL ?? "", "Kynes-Operator": OPERATOR },
    data: { label: "two\rlines", subject: { kind: "other", id: "x" }, directives: ["Line one\rLine two"] },
  });
  expect(signed.status()).toBe(201);

  await page.getByRole("link", { name: "See your tokens" }).click();
  const live = page.getByRole("list", { name: "Live tokens" });
  const item = (label: RegExp) =>
    live.getByRole("listitem").filter({ has: page.getByRole("heading", { name: label }) });
  await expect(marks(item(/^two/), "U+000D")).toHaveCount(2);
  for (const mark of ["U+202E", "U+200B"]) await expect(marks(item(/^invoice/), mark)).toBeVisible();
  await checkView(page, "tokens-hidden-characters");
});

test("an agent submits token requests and the operator edits and approves one, denies another, and sees conflicts", async ({
  page,
  request,
  baseURL,
}) => {
  const futureExpiry = new Date(Date.now() + 24 * 3_600_000).toISOString().replace(/\.\d{3}Z$/, "Z");

  // 1. Agent submits a token request signed with its client's key (no session or Origin needed).
  const submitted = await submitRequest(request, baseURL ?? "", {
    label: "Agent requested deploy",
    subject: { kind: "t3-thread", id: "agent-thread-1" },
    "operator-choice": { delegable: true },
    grants: [
      { name: "merge", value: "wyrd-company/kynes", delegable: true },
      { name: "release", value: "wyrd-company/kynes", delegable: false },
    ],
    directives: ["Wait for CI"],
    "expires-at": futureExpiry,
  });
  expect(submitted.status()).toBe(201);
  const firstReq = await submitted.json();
  expect(firstReq.status).toBe("pending");

  // 2. Agent submits a second request to test denial, plus a third to test repeat-decision conflict.
  const secondSubmitted = await submitRequest(request, baseURL ?? "", {
    label: "Too broad\u200B request",
    subject: { kind: "other", id: "untrusted-agent" },
    grants: [{ name: "release", value: "wyrd-company/kynes", delegable: true }],
  });
  expect(secondSubmitted.status()).toBe(201);

  const thirdSubmitted = await submitRequest(request, baseURL ?? "", {
    label: "Concurrent race request",
    subject: { kind: "t3-thread", id: "agent-thread-3" },
    grants: [{ name: "merge", value: "wyrd-company/kynes", delegable: false }],
  });
  expect(thirdSubmitted.status()).toBe(201);
  const thirdReq = await thirdSubmitted.json();

  // Operator signs in, sees pending count badge in navigation, and opens Requests.
  await signIn(page);
  const requestsNav = page.getByRole("navigation", { name: "Main" }).getByRole("link", { name: /Requests/ });
  await expect(requestsNav).toContainText("3");
  await requestsNav.click();
  await expect(page).toHaveURL(/\/requests$/);
  await expect(page.getByRole("heading", { level: 1, name: "Requests" })).toBeVisible();
  const list = page.getByRole("list", { name: "Requests waiting for you" });
  await expect(list).toContainText("Agent requested deploy");
  await expect(marks(list, "U+200B").first()).toBeVisible();
  await expect(list.getByText("From client development")).toHaveCount(3);
  await checkView(page, "requests-pending");

  // Operator reviews the first request, edits label and removes the second grant, previews, and signs.
  const firstRow = list.getByRole("listitem").filter({ hasText: "Agent requested deploy" });
  await firstRow.getByRole("link", { name: "Review" }).click();
  await expect(page).toHaveURL(new RegExp(`/requests/${firstReq.id}$`));
  await expect(page.getByRole("heading", { level: 1, name: "Review token request" })).toBeVisible();
  await expect(page.getByLabel("Label")).toHaveValue("Agent requested deploy");
  await expect(page.getByText("From client development")).toBeVisible();
  await checkView(page, "request-review");

  await page.getByLabel("Label").fill("Agent deploy (edited)");
  await page.getByRole("button", { name: "Remove grant 2" }).click();
  await page.getByRole("button", { name: "Preview" }).click();
  const preview = page.getByTestId("preview");
  await expect(preview).toContainText('label("Agent deploy (edited)");');
  await expect(preview).toContainText('grant("merge", "wyrd-company/kynes");');
  await expect(preview).not.toContainText('grant("release", "wyrd-company/kynes");');

  await page.getByRole("button", { name: "Approve and sign token" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Token signed" })).toBeVisible();
  const issuedToken = (await page.getByTestId("signed-token").textContent()) ?? "";
  expect(issuedToken).toMatch(new RegExp(`^kynes\\.${OPERATOR}\\.[A-Za-z0-9_=-]+$`));

  // Operator denies the second request via the confirmation dialog (Cancel focused by default).
  await page.getByRole("link", { name: "Back to requests" }).click();
  await expect(page).toHaveURL(/\/requests$/);
  const secondRow = page.getByRole("list", { name: "Requests waiting for you" }).getByRole("listitem").filter({
    hasText: "Too broad",
  });
  await secondRow.getByRole("link", { name: "Review" }).click();
  await page.getByRole("button", { name: "Deny request" }).click();
  const dialog = page.getByRole("alertdialog");
  await expect(dialog.getByRole("button", { name: "Cancel" })).toBeFocused();
  await dialog.getByRole("button", { name: "Deny request" }).click();
  await expect(page.getByText("No token was signed for this request.")).toBeVisible();
  await expect(page.getByText("From client development")).toBeVisible();
  await checkView(page, "request-denied");

  // Simulate a concurrent decision on the third request before the operator clicks Approve.
  await page.goto(`/requests/${thirdReq.id}`);
  await page.getByRole("button", { name: "Preview" }).click();
  await expect(page.getByTestId("preview")).toBeVisible();
  const concurrentDeny = await page.request.post(`/api/requests/${thirdReq.id}/deny`, {
    headers: { Origin: baseURL ?? "", "Kynes-Operator": OPERATOR },
    data: {},
  });
  expect(concurrentDeny.status()).toBe(200);
  await page.getByRole("button", { name: "Approve and sign token" }).click();
  await expect(page.getByText("This request was already decided")).toBeVisible();
  await expect(page.getByText("No token was signed for this request.")).toBeVisible();
});

test("an operator finishes an approval whose token could not be stored", async ({ page, request, baseURL }) => {
  const submitted = await submitRequest(request, baseURL ?? "", {
    label: "Signed on a full disk",
    subject: { kind: "t3-thread", id: "agent-thread-4" },
    grants: [{ name: "merge", value: "wyrd-company/kynes", delegable: true }],
  });
  const { id } = await submitted.json();
  await signIn(page);
  await page.goto(`/requests/${id}`);
  await page.getByLabel("Label").fill("Signed on a full disk (edited)");
  await page.getByRole("button", { name: "Preview" }).click();
  await page.request.get("/dev/storing?works=false");
  await page.getByRole("button", { name: "Approve and sign token" }).click();
  await expect(page.getByText("The token is signed but not stored")).toBeVisible();
  await expect(page.getByText("Signed on a full disk (edited)")).toBeVisible();
  // What was approved can only be stored: there is no field to edit, and nothing to deny.
  await expect(page.getByRole("textbox")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Deny request" })).toHaveCount(0);
  await checkView(page, "request-not-stored");

  // It waits for them in the list, also after they went away.
  const nav = page.getByRole("navigation", { name: "Main" }).getByRole("link", { name: /Requests/ });
  await expect(nav).toContainText("1");
  await nav.click();
  const item = page.getByRole("listitem").filter({ hasText: "Signed on a full disk (edited)" });
  await expect(item).toContainText("Token not stored");
  await checkView(page, "requests-not-stored");
  await page.reload();
  await item.getByRole("link", { name: "Finish" }).click();

  // While storing still fails it says so and stays; once it works, the approval ends as any other does.
  await page.getByRole("button", { name: "Store the token" }).click();
  await expect(page.getByText("The token was not stored")).toBeVisible();
  await checkView(page, "request-still-not-stored");
  await page.request.get("/dev/storing?works=true");
  await page.getByRole("button", { name: "Store the token" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Token signed" })).toBeVisible();
  await expect(page.getByText("The agent that asked collects this token by itself")).toBeVisible();
  // The way on comes before the token, which fills a phone's screen.
  const back = await page.getByRole("link", { name: "Back to requests" }).boundingBox();
  const token = await page.getByTestId("signed-token").boundingBox();
  expect((back?.y ?? Infinity) + (back?.height ?? 0)).toBeLessThanOrEqual(token?.y ?? 0);
  await expect(page.getByTestId("signed-token")).toContainText(`kynes.${OPERATOR}.`);
  await expect(nav).not.toContainText("1");
  await checkView(page, "request-stored");
  await page.goto(`/requests/${id}`);
  await expect(page.getByText("Approved", { exact: true })).toBeVisible();
  const tokens = await (await page.request.get("/api/tokens")).json();
  const label = "Signed on a full disk (edited)";
  expect(tokens.tokens.filter((token: { label: string }) => token.label === label)).toHaveLength(1);
});

test("a request whose signing was interrupted says that it yields no token", async ({ page, request, baseURL }) => {
  const submitted = await submitRequest(request, baseURL ?? "", {
    label: "Interrupted by a restart",
    subject: { kind: "t3-thread", id: "agent-thread-5" },
  });
  const { id } = await submitted.json();
  await signIn(page);
  const denied = await page.request.post(`/api/requests/${id}/deny`, {
    headers: { Origin: baseURL ?? "", "Kynes-Operator": OPERATOR },
    data: {},
  });
  expect(denied.status()).toBe(200);
  // The development service cannot be stopped while it signs, so its answers are given what such a request has after the next start.
  await page.route(/\/api\/requests(\?|\/)/, async (route) => {
    const response = await route.fetch();
    const body = await response.json();
    for (const entry of body.requests ?? [body])
      if (entry.id === id) Object.assign(entry, { status: "interrupted", approved: entry.requested });
    await route.fulfill({ response, json: body });
  });
  await page.goto("/requests");
  await page.getByLabel("Show decided requests").click();
  const item = page.getByRole("listitem").filter({ hasText: "Interrupted by a restart" });
  await expect(item).toContainText("Interrupted");
  // It has no token, so neither view calls it approved.
  await expect(item).not.toContainText(/approved/i);
  await item.getByRole("link", { name: "View" }).click();
  await expect(page.getByText("The agent has to submit a new request.")).toBeVisible();
  await expect(page.getByRole("main")).not.toContainText(/approved/i);
  await expect(page.getByRole("button", { name: /Store|Copy/ })).toHaveCount(0);
  await checkView(page, "request-interrupted");
});

test("a request from before clients were authenticated is shown as not authenticated", async ({
  page,
  request,
  baseURL,
}) => {
  const submitted = await submitRequest(request, baseURL ?? "", {
    label: "Sent before the upgrade",
    subject: { kind: "t3-thread", id: "earlier" },
  });
  const { id } = await submitted.json();
  // The development service starts with an empty database, so its answers are given the null that such a request has.
  await page.route(/\/api\/requests(\?|\/)/, async (route) => {
    const response = await route.fetch();
    const body = await response.json();
    for (const entry of body.requests ?? [body]) entry.client = null;
    await route.fulfill({ response, json: body });
  });

  await signIn(page);
  await page.goto("/requests");
  const item = page.getByRole("listitem").filter({ hasText: "Sent before the upgrade" });
  await expect(item).toContainText("Client not authenticated");
  await expect(page.getByText("From client")).toHaveCount(0);
  await checkView(page, "requests-not-authenticated");
  await item.getByRole("link", { name: "Review" }).click();
  await expect(page.getByText("Client not authenticated")).toBeVisible();
  await expect(page.getByText("anyone who could reach Kynes may have sent it")).toBeVisible();
  await checkView(page, "request-review-not-authenticated");

  await page.unroute(/\/api\/requests(\?|\/)/);
  const denied = await page.request.post(`/api/requests/${id}/deny`, {
    headers: { Origin: baseURL ?? "", "Kynes-Operator": OPERATOR },
    data: {},
  });
  expect(denied.status()).toBe(200);
});

test("untouched request expiry round-trips, cross-operator conflicts stay visible, and long labels fit mobile dialogs", async ({
  page,
  browser,
  request,
  baseURL,
}) => {
  // 1. Approving an untouched request with seconds during a DST fallback hour preserves the exact instant.
  const exactExpiry = "2031-11-02T09:30:47Z";
  const dstSubmitted = await submitRequest(request, baseURL ?? "", {
    label: "Exact DST expiry",
    subject: { kind: "t3-thread", id: "agent-dst" },
    grants: [{ name: "merge", value: "wyrd-company/kynes", delegable: false }],
    "expires-at": exactExpiry,
  });
  expect(dstSubmitted.status()).toBe(201);
  const dstReq = await dstSubmitted.json();

  await signIn(page);
  await page.goto(`/requests/${dstReq.id}`);
  await page.getByRole("button", { name: "Preview" }).click();
  await expect(page.getByTestId("preview")).toBeVisible();
  const approveResponse = page.waitForResponse(
    (resp) => resp.url().endsWith(`/api/requests/${dstReq.id}/approve`) && resp.status() === 201,
  );
  await page.getByRole("button", { name: "Approve and sign token" }).click();
  const approvedBody = await (await approveResponse).json();
  expect(approvedBody.request.approved["expires-at"]).toBe(exactExpiry);
  expect(approvedBody.token["expires-at"]).toBe(exactExpiry);

  // 2. Two distinct operator sessions: when boblangley decides a request, alice sees a neutral conflict notice (not 404).
  const aliceContext = await browser.newContext({ baseURL });
  const alicePage = await aliceContext.newPage();
  await alicePage.goto("/dev/sign-in?operator=alice");
  await alicePage.getByRole("navigation", { name: "Main" }).getByRole("link", { name: "Key" }).click();
  await alicePage.getByRole("button", { name: "Create keypair" }).click();
  await expect(alicePage.getByTestId("public-key")).toBeVisible();

  for (const staleAction of ["approve", "deny"] as const) {
    const submitted = await submitRequest(request, baseURL ?? "", {
      label: `Cross-operator ${staleAction}`,
      subject: { kind: "t3-thread", id: `race-${staleAction}` },
      grants: [{ name: "merge", value: "wyrd-company/kynes", delegable: false }],
    });
    expect(submitted.status()).toBe(201);
    const raced = await submitted.json();

    await alicePage.goto(`/requests/${raced.id}`);
    if (staleAction === "approve") {
      await alicePage.getByRole("button", { name: "Preview" }).click();
      await expect(alicePage.getByTestId("preview")).toBeVisible();
    } else {
      await expect(alicePage.getByRole("button", { name: "Deny request" })).toBeVisible();
    }

    // boblangley denies the request in his own session before alice submits her decision.
    const bobDeny = await page.request.post(`/api/requests/${raced.id}/deny`, {
      headers: { Origin: baseURL ?? "", "Kynes-Operator": OPERATOR },
      data: {},
    });
    expect(bobDeny.status()).toBe(200);

    if (staleAction === "approve") {
      await alicePage.getByRole("button", { name: "Approve and sign token" }).click();
    } else {
      await alicePage.getByRole("button", { name: "Deny request" }).click();
      await alicePage.getByRole("alertdialog").getByRole("button", { name: "Deny request" }).click();
    }
    const notice = alicePage.getByRole("alert");
    await expect(notice).toContainText("Another operator has decided this request.");
    await expect(notice).toContainText(`Cross-operator ${staleAction}`);
    await expect(notice).toBeFocused();
    await expect(alicePage.getByRole("button", { name: /Approve and sign token|Deny request/ })).toHaveCount(0);
    await expect(alicePage.getByText("Request not found")).toHaveCount(0);
  }
  await aliceContext.close();

  // 3. A 64-character unbroken label fits inside a 390px phone viewport denial dialog without clipping buttons.
  const longLabel = "A".repeat(64);
  const longSubmitted = await submitRequest(request, baseURL ?? "", {
    label: longLabel,
    subject: { kind: "other", id: "mobile-dialog" },
    grants: [],
  });
  expect(longSubmitted.status()).toBe(201);
  const longReq = await longSubmitted.json();

  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(`/requests/${longReq.id}`);
  await page.getByRole("button", { name: "Deny request" }).click();
  const dialog = page.getByRole("alertdialog");
  await expect(dialog).toBeVisible();
  const dims = await dialog.evaluate((el) => ({
    clientWidth: el.clientWidth,
    scrollWidth: el.scrollWidth,
  }));
  expect(dims.scrollWidth).toBeLessThanOrEqual(dims.clientWidth);
  for (const name of ["Cancel", "Deny request"]) {
    const box = await dialog.getByRole("button", { name }).boundingBox();
    expect(box).not.toBeNull();
    if (!box) throw new Error(`missing bounding box for ${name}`);
    expect(box.x).toBeGreaterThanOrEqual(0);
    expect(box.x + box.width).toBeLessThanOrEqual(390);
  }
  await dialog.getByRole("button", { name: "Cancel" }).click();
});
