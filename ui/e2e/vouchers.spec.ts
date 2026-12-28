import { setTimeout as delay } from "node:timers/promises";
import { expect, type Locator, type Page, test } from "@playwright/test";
import { submitRequest } from "./agent";
import { checkView } from "./check";
import { call, createTemplate, hold, revise, signInAs } from "./session";

const CREATION = /\/api\/vouchers$/;
const CANCELLATION = /\/api\/vouchers\/[a-f\d]+\/cancel$/;
const WIRE = /^kynes-voucher\.[A-Za-z0-9_-]{43}$/;

const heading = (page: Page, name: string) => page.getByRole("heading", { name, level: 1, exact: true });
const copy = (page: Page) => page.getByRole("button", { name: "Copy voucher" });
const text = (page: Page) => page.getByTestId("voucher-text");
const preview = (page: Page) => page.getByRole("button", { name: /^Preview( again)?$/ });
const create = (page: Page) => page.getByRole("button", { name: "Create voucher", exact: true });
const limits = (page: Page) => page.getByRole("group", { name: "The voucher can be used for" });
const cancelDialog = (page: Page) => page.getByRole("alertdialog", { name: "Cancel voucher?" });

async function signIn(page: Page, suffix: string) {
  await signInAs(page, `voucher-${suffix}`);
  await call(page, "POST", "/api/key");
}

async function checked(page: Page, name: string, mask = false) {
  const viewport = page.viewportSize();
  await page.setViewportSize({ width: 390, height: 844 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  if (viewport) await page.setViewportSize(viewport);
  await checkView(page, name, mask ? [text(page)] : []);
}

async function checkVoucherSizes(
  page: Page,
  name: string,
  atSize: (width: number) => Promise<void>,
  mask: Locator[] = [],
) {
  const viewport = page.viewportSize();
  await expect(page.locator('[data-sonner-toast][data-type="success"]')).toHaveCount(0, { timeout: 10_000 });
  for (const [width, height] of [
    [1280, 800],
    [390, 664],
    [320, 568],
  ]) {
    await page.setViewportSize({ width, height });
    for (const colorScheme of ["light", "dark"] as const) {
      await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
      await atSize(width);
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
      if (process.env.KYNES_SCREENSHOTS) {
        await page.screenshot({
          path: `${process.env.KYNES_SCREENSHOTS}/voucher-followup-${name}-${width}-${colorScheme}.png`,
          animations: "disabled",
          mask,
          maskColor: "#535a6e",
        });
      }
    }
  }
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "reduce" });
  if (viewport) await page.setViewportSize(viewport);
}

async function start(page: Page, label: string) {
  await page.goto("/vouchers/new");
  await page.getByLabel("Label", { exact: true }).fill(label);
}

async function issue(page: Page, voucher: string, id: string) {
  return submitRequest(page.request, new URL(page.url()).origin, { voucher, subject: { kind: "t3-thread", id } });
}

/** Only the web creation response supplies its text. All uses are against this test's loopback service. */
async function openCreated(page: Page) {
  const response = page.waitForResponse(
    (response) => CREATION.test(response.url()) && response.request().method() === "POST",
  );
  await create(page).click();
  const answer = await response;
  expect(answer.status()).toBe(201);
  expect(answer.headers()["cache-control"]).toBe("no-store");
  await expect(heading(page, "Voucher created")).toBeVisible();
  const value = await text(page).innerText();
  expect(WIRE.test(value)).toBe(true);
  const footprint = await page.evaluate(
    (secret) => ({
      copies: document.body.textContent.split(secret).length - 1,
      persisted: [
        location.href,
        JSON.stringify(history.state),
        JSON.stringify(localStorage),
        JSON.stringify(sessionStorage),
      ].some((part) => part.includes(secret)),
    }),
    value,
  );
  expect(footprint).toEqual({ copies: 1, persisted: false });
  return { value, id: (await answer.json()).voucher.id as string };
}

async function noTextLeft(page: Page, value: string) {
  await expect(text(page)).toHaveCount(0);
  const found = await page.evaluate(
    (secret) =>
      [
        location.href,
        JSON.stringify(history.state),
        JSON.stringify(localStorage),
        JSON.stringify(sessionStorage),
        document.body.textContent,
      ].some((part) => part.includes(secret)),
    value,
  );
  expect(found).toBe(false);
}

test("blank creation locks the form, copies once and forgets the text through history and reload", async ({ page }) => {
  await signIn(page, "blank");
  await page.goto("/vouchers");
  await expect(page.getByText("No live vouchers")).toBeVisible();
  await checked(page, "vouchers-empty");
  await page.getByRole("link", { name: "New voucher" }).click();
  const label = page.getByLabel("Label", { exact: true });
  await label.fill("Evening release");
  await expect(limits(page).getByRole("radio", { name: "24 hours" })).toBeChecked();
  await expect(page.getByLabel("Most tokens it yields")).toHaveValue("1");
  await checked(page, "voucher-new-blank");
  await preview(page).click();
  await expect(page.getByRole("heading", { name: "Voucher preview" })).toBeFocused();
  await label.fill("Evening releases");
  await expect(create(page)).toHaveCount(0);
  await preview(page).click();
  await checked(page, "voucher-preview");
  const release = await hold(page, CREATION, (method) => method === "POST");
  let sent = 0;
  page.on("request", (request) => {
    if (CREATION.test(request.url()) && request.method() === "POST") sent += 1;
  });
  const creating = openCreated(page);
  try {
    await expect(page.getByRole("button", { name: "Creating…" })).toBeDisabled();
    await expect(label).toBeDisabled();
    await expect(page.getByRole("button", { name: "Save as template" })).toBeDisabled();
    await page.getByRole("button", { name: "Creating…" }).dispatchEvent("click");
    expect(sent).toBe(1);
  } finally {
    await release();
  }
  const { value, id } = await creating;
  await expect(page.getByText("Whoever has this text can use the voucher. Share it privately.")).toBeVisible();
  await checked(page, "voucher-created", true);
  await copy(page).click();
  const exact = await page.evaluate(async (secret) => (await navigator.clipboard.readText()) === secret, value);
  expect(exact).toBe(true);
  await page.evaluate(() => navigator.clipboard.writeText(""));
  await page.goBack();
  await expect(heading(page, "Vouchers")).toBeVisible();
  await noTextLeft(page, value);
  await page.goForward();
  await expect(heading(page, "New voucher")).toBeVisible();
  await noTextLeft(page, value);
  await page.reload();
  await expect(heading(page, "New voucher")).toBeVisible();
  await noTextLeft(page, value);
  await page.goto(`/vouchers/${id}`);
  await expect(heading(page, "Evening releases")).toBeVisible();
  await expect(page).toHaveTitle("Evening releases · Kynes");
  await noTextLeft(page, value);
  expect(JSON.stringify(await call(page, "GET", `/api/vouchers/${id}`)).includes(value)).toBe(false);
  expect(JSON.stringify(await call(page, "GET", "/api/vouchers?state=all")).includes(value)).toBe(false);
});

test("template limits prefill the voucher, used threads appear, and both cancellation choices work", async ({
  page,
}) => {
  await signIn(page, "team");
  const template = await createTemplate(page, "voucher-release", {
    label: "Release on schedule",
    limits: { "valid-for-seconds": 28_800, "max-tokens": 3 },
  });
  await page.goto(`/templates/${template}`);
  await page.getByRole("link", { name: "New voucher" }).click();
  await expect(page.getByText("Filled in from voucher-release, revision 1.")).toBeVisible();
  await expect(limits(page).getByRole("radio", { name: "8 hours" })).toBeChecked();
  await expect(page.getByLabel("Most tokens it yields")).toHaveValue("3");
  await preview(page).click();
  await expect(page.getByText("Give the grant a value.")).toBeVisible();
  await page
    .getByRole("group", { name: "Grant 2" })
    .getByLabel("Value")
    .fill(`repository-${"x".repeat(160)}`);
  await checked(page, "voucher-new-template");
  await preview(page).click();
  await expect(page.getByRole("region", { name: "Voucher preview" }).getByRole("term")).toHaveText([
    "Label",
    "Grants",
    "Directives",
    "Expires",
    "Voucher limits",
  ]);
  const { value, id } = await openCreated(page);
  await page.getByRole("link", { name: "View voucher" }).click();
  await revise(page, template, 1, { label: "Different terms", limits: { "max-tokens": 1 } });
  expect((await issue(page, value, "release-thread")).status()).toBe(201);
  await page.reload();
  await expect(page.getByText("1 of 3 used")).toBeVisible();
  await expect(page.getByText("release-thread")).toBeVisible();
  await expect(heading(page, "Release on schedule")).toBeVisible();
  await checked(page, "voucher-detail");
  await page.goto("/tokens");
  await expect(page.getByRole("link", { name: "From voucher" })).toHaveAttribute("href", `/vouchers/${id}`);
  await page.getByRole("link", { name: "From voucher" }).click();
  await page.getByRole("button", { name: "Cancel voucher", exact: true }).click();
  const dialog = cancelDialog(page);
  await expect(dialog.getByRole("button", { name: "Back to voucher" })).toBeFocused();
  await expect(dialog.getByText("including any produced while this is open", { exact: false })).toBeVisible();
  const threads = dialog.getByRole("region", { name: "Threads and their tokens" });
  expect(await threads.evaluate((element) => element.clientHeight)).toBe(
    await threads.getByRole("list").evaluate((element) => element.clientHeight),
  );
  await checked(page, "voucher-cancel-question");
  await dialog.getByRole("button", { name: "Cancel voucher only" }).click();
  await expect(page.getByText("Voucher cancelled", { exact: true })).toBeVisible();
  await expect(page.getByText("0 tokens are revoked.", { exact: true })).toBeVisible();
  expect((await issue(page, value, "blocked-thread")).status()).toBe(403);
  const kept = await call(page, "GET", `/api/vouchers/${id}`);
  expect(kept.tokens.map(({ state }: { state: string }) => state)).toEqual(["live"]);

  await page.getByRole("button", { name: "Revoke tokens", exact: true }).click();
  const revokeDialog = page.getByRole("alertdialog", { name: "Revoke tokens?" });
  await expect(revokeDialog.getByText("This voucher has already ended.", { exact: false })).toBeVisible();
  await expect(revokeDialog.getByText("Revocation is permanent.", { exact: false })).toBeVisible();
  await expect(revokeDialog.getByRole("button", { name: "Cancel voucher only" })).toHaveCount(0);
  await revokeDialog.getByRole("button", { name: "Revoke tokens" }).click();
  await expect(page.getByRole("status").filter({ hasText: "1 token is revoked" })).toContainText("release-thread");
  await expect(page.getByRole("button", { name: "Revoke tokens", exact: true })).toHaveCount(0);
  await checked(page, "voucher-cancelled");
  await page.goto("/vouchers");
  await expect(page.getByRole("link", { name: /Release on schedule/ })).toHaveCount(0);
  await page.getByRole("switch", { name: "Show all vouchers" }).click();
  await expect(page.getByRole("link", { name: /Release on schedule.*1 of 3 used.*Cancelled/s })).toBeVisible();
  await checked(page, "vouchers-all");
});

test("a voucher page reopens its template draft, keeping a fixed date as a choice", async ({ page }) => {
  await signIn(page, "template");
  await start(page, "Backup window");
  await limits(page).getByRole("radio", { name: "No time limit" }).click();
  await page.getByLabel("Most tokens it yields").fill("");
  await preview(page).click();
  await expect(page.getByText("Choose a time limit or a maximum number of tokens.")).toBeVisible();
  await limits(page).getByRole("radio", { name: "Until a date" }).click();
  await page.getByLabel("Last date and time it can be used").fill("2090-08-01T08:00");
  await page.getByLabel("Most tokens it yields").fill("5");
  await page.getByRole("button", { name: "Save as template" }).click();
  await expect(heading(page, "Save as template")).toBeVisible();
  await expect(limits(page).getByRole("radio", { checked: true })).toHaveCount(0);
  await page.getByRole("button", { name: "Back to new voucher" }).click();
  await expect(page.getByLabel("Last date and time it can be used")).toHaveValue("2090-08-01T08:00");
  await expect(page.getByLabel("Most tokens it yields")).toHaveValue("5");
  await preview(page).click();
  await openCreated(page);
  await page.getByRole("link", { name: "View voucher" }).click();
  await page.getByRole("link", { name: "Save as template" }).click();
  await expect(page.getByLabel("Label", { exact: true })).toHaveValue("Backup window");
  await expect(page.getByLabel("Most tokens it yields")).toHaveValue("5");
  await expect(page.getByText("This voucher has a fixed deadline.", { exact: false })).toBeVisible();
  await expect(limits(page).getByRole("radio", { checked: true })).toHaveCount(0);
  await checked(page, "voucher-save-template");
  const name = page.getByRole("textbox", { name: "Name", exact: true });
  await name.fill("backup-window");
  await page.getByLabel("Label", { exact: true }).fill("Edited backup window terms");
  await page.getByRole("link", { name: "Back to voucher" }).click();
  await page.getByRole("link", { name: "Save as template" }).click();
  await expect(name).toHaveValue("backup-window");
  await expect(page.getByLabel("Label", { exact: true })).toHaveValue("Edited backup window terms");
  await checked(page, "template-reopened-from-voucher-page");
  await page.getByRole("button", { name: "Save template" }).click();
  await expect(page.getByText("Choose a duration for the voucher or no time limit.")).toBeVisible();
  await limits(page).getByRole("radio", { name: "1 hour" }).click();
  await page.getByRole("button", { name: "Save template" }).click();
  await expect(heading(page, "voucher-template/backup-window")).toBeVisible();
  await expect(page.getByRole("definition").filter({ hasText: "Usable for 1 hour, 5 tokens at most" })).toBeVisible();
});

test("a refusal needs a new preview and an unanswered creation is never repeated", async ({ page }) => {
  await signIn(page, "lost");
  await call(page, "POST", "/api/vouchers", {
    label: "Unanswered approval",
    "lifetime-seconds": 86_400,
    limits: { "valid-for-seconds": 86_400, "max-tokens": 2 },
  });
  await start(page, "Unanswered approval");
  await preview(page).click();
  let attempts = 0;
  await page.route(CREATION, async (route) => {
    attempts += 1;
    if (attempts === 1) {
      await route.fulfill({
        status: 422,
        json: { code: "invalid-request", message: "Review the token limit.", field: "limits.max-tokens" },
      });
    } else {
      const response = await route.fetch();
      expect(response.status()).toBe(201);
      await route.abort("connectionreset");
    }
  });
  await create(page).click();
  const refusal = page.getByRole("alert").filter({ hasText: "Review the token limit." });
  await expect(refusal).toBeFocused();
  await expect(refusal).toBeInViewport();
  await expect(create(page)).toBeDisabled();
  await create(page).dispatchEvent("click");
  expect(attempts).toBe(1);
  await preview(page).click();
  await create(page).click();
  const unknown = page.getByRole("alert").filter({ hasText: "A voucher may have been created" });
  await expect(unknown).toBeFocused();
  await expect(unknown).toBeInViewport();
  await expect(unknown.getByRole("link", { name: "Unanswered approval" })).toHaveCount(1);
  await expect(unknown.getByText(/Created /)).toBeVisible();
  await expect(page.getByRole("button", { name: "Save as template" })).toBeEnabled();
  await expect(create(page)).toBeDisabled();
  await create(page).dispatchEvent("click");
  expect(attempts).toBe(2);
  await checked(page, "voucher-create-unknown");
  await unknown.getByRole("button", { name: "Return to form" }).click();
  await expect(page.getByLabel("Label", { exact: true })).toHaveValue("Unanswered approval");
  await expect(create(page)).toHaveCount(0);
  await expect(preview(page)).toBeEnabled();
});

test("an unanswered creation ignores the cached list while offline and until a new reading arrives", async ({
  page,
  context,
}) => {
  await signIn(page, "cached");
  await page.goto("/vouchers");
  await page.getByRole("switch", { name: "Show all vouchers" }).click();
  await expect(page.getByRole("heading", { name: "You have no vouchers" })).toBeVisible();
  await page.getByRole("link", { name: "New voucher" }).first().click();
  await page.getByLabel("Label", { exact: true }).fill("Created without a reply");
  await preview(page).click();

  const list = /\/api\/vouchers\?state=all$/;
  const release = await hold(page, list);
  await page.route(
    CREATION,
    async (route) => {
      expect((await route.fetch()).status()).toBe(201);
      await context.setOffline(true);
      await route.abort("connectionreset");
    },
    { times: 1 },
  );
  await create(page).click();
  const recovery = page.getByRole("alert").filter({ hasText: "A voucher may have been created" });
  try {
    await expect(recovery.getByText(/could not be checked while the browser is offline/)).toBeVisible();
    await expect(recovery.getByText(/No voucher with these terms/)).toHaveCount(0);
    await expect(recovery.getByRole("button", { name: "Check again" })).toBeDisabled();
    await context.setOffline(false);
    await expect(recovery.getByText(/Looking up vouchers/)).toBeVisible();
    await expect(recovery.getByText(/No voucher with these terms/)).toHaveCount(0);
  } finally {
    await release();
  }
  await expect(recovery.getByRole("link", { name: "Created without a reply" })).toBeVisible();
  await preview(page).click();
  await expect(page.getByRole("heading", { name: "Voucher preview" })).toBeFocused();
  await expect(create(page)).toBeDisabled();
  await expect(create(page)).toHaveAccessibleDescription(/Check the earlier attempt/);
  await page
    .getByRole("region", { name: "Voucher preview" })
    .getByRole("link", { name: "A voucher may have been created" })
    .click();
  await expect(recovery).toBeFocused();
});

test("a new token during confirmation is revoked, even when the cancellation reply is lost", async ({ page }) => {
  await signIn(page, "concurrent");
  await start(page, "Overnight approvals");
  await page.getByLabel("Most tokens it yields").fill("2");
  await preview(page).click();
  const { value, id } = await openCreated(page);
  await page.getByRole("link", { name: "View voucher" }).click();
  await expect(page.getByText("0 of 2 used")).toBeVisible();
  await checked(page, "voucher-unused");
  await page.goto("/vouchers");
  await expect(page.getByRole("link", { name: /Overnight approvals.*0 of 2 used.*Live/s })).toBeVisible();
  await checked(page, "vouchers-live");
  await page.getByRole("link", { name: /Overnight approvals/ }).click();
  await page.getByRole("button", { name: "Cancel voucher", exact: true }).click();
  const dialog = cancelDialog(page);
  await expect(dialog.getByText(/Usage as of.*0 of 2 used/)).toBeVisible();
  expect((await issue(page, value, "during-confirmation")).status()).toBe(201);
  await expect(dialog.getByText("during-confirmation")).toBeVisible({ timeout: 8_000 });
  let attempted = 0;
  await page.route(CANCELLATION, async (route) => {
    attempted += 1;
    // This token arrives after the last displayed count, but before cancellation commits.
    expect((await issue(page, value, "just-before-cancel")).status()).toBe(201);
    const answer = await route.fetch();
    expect(answer.status()).toBe(200);
    await route.abort("connectionreset");
  });
  await dialog.getByRole("button", { name: "Cancel and revoke" }).click();
  await expect(page.getByRole("status").filter({ hasText: "2 tokens are revoked" })).toContainText(
    "just-before-cancel",
  );
  await expect(page.getByText("Kynes found the voucher cancelled")).toBeVisible();
  expect(attempted).toBe(1);
  expect((await call(page, "GET", `/api/vouchers/${id}`)).tokens.map(({ state }: { state: string }) => state)).toEqual([
    "revoked",
    "revoked",
  ]);
});

test("clipboard refusal, tab restoration and a replacement operator cannot recover the text", async ({
  page,
  context,
}) => {
  await signIn(page, "handoff");
  await start(page, "Clipboard handoff");
  await preview(page).click();
  const reloaded = await openCreated(page);
  await page.reload();
  await expect(heading(page, "New voucher")).toBeVisible();
  await noTextLeft(page, reloaded.value);
  const closing = await context.newPage();
  await start(closing, "Close the tab");
  await preview(closing).click();
  const closed = await openCreated(closing);
  await closing.close();
  await page.goto(`/vouchers/${closed.id}`);
  await noTextLeft(page, closed.value);

  await start(page, "Restore the tab");
  await preview(page).click();
  const first = await openCreated(page);
  await page.evaluate(() => {
    navigator.clipboard.writeText = async () => {
      throw new DOMException("Denied", "NotAllowedError");
    };
  });
  await copy(page).click();
  await expect(page.getByText("The browser did not allow copying.", { exact: false })).toBeVisible();
  await expect(text(page)).toBeVisible();
  await page.evaluate(() => window.dispatchEvent(new PageTransitionEvent("pagehide", { persisted: true })));
  await page.evaluate(() => window.dispatchEvent(new PageTransitionEvent("pageshow", { persisted: true })));
  await expect(heading(page, "Voucher text is gone")).toBeVisible();
  await noTextLeft(page, first.value);

  await start(page, "Second handoff");
  await preview(page).click();
  const second = await openCreated(page);
  const other = await context.newPage();
  try {
    await signInAs(other, "voucher-replacement");
    await expect(page.getByText("Signed in as voucher-replacement")).toBeVisible();
    await noTextLeft(page, second.value);
    await page.goto(`/vouchers/${second.id}`);
    await expect(page.getByText("Voucher not found")).toBeVisible();
    await noTextLeft(page, second.value);
  } finally {
    await other.close();
  }
});

test("an unstored token says the voucher approved its request", async ({ page }) => {
  await signIn(page, "unstored");
  await start(page, "Unstored release");
  await preview(page).click();
  const { value, id } = await openCreated(page);
  expect((await page.request.get("/dev/storing?works=false")).status()).toBe(204);
  const refused = await issue(page, value, "waiting-on-storage").finally(async () => {
    expect((await page.request.get("/dev/storing?works=true")).status()).toBe(204);
  });
  expect(refused.status()).toBe(503);
  expect((await refused.json()).code).toBe("token-not-stored");
  await page.goto("/requests");
  await page
    .getByRole("listitem")
    .filter({ hasText: "Unstored release" })
    .getByRole("link", { name: "Finish" })
    .click();
  await expect(page.getByText("The token is signed but not stored")).toBeVisible();
  await expect(page.getByRole("link", { name: "voucher", exact: true })).toHaveAttribute("href", `/vouchers/${id}`);
  await expect(page.getByText(/Your voucher approved this request/)).toBeVisible();
  await checked(page, "voucher-unstored-request");
  await page.getByRole("link", { name: "voucher", exact: true }).click();
  await expect(page.getByText("1 of 1 used")).toBeVisible();
  await expect(page.getByText("The count includes uses", { exact: false })).toBeVisible();
  await expect(page.getByText("This voucher has produced no stored tokens.")).toBeVisible();
  await page.getByRole("button", { name: "Revoke tokens", exact: true }).click();
  await page
    .getByRole("alertdialog", { name: "Revoke tokens?" })
    .getByRole("button", { name: "Revoke tokens" })
    .click();
  await expect(page.getByRole("status").filter({ hasText: "There were no stored tokens to revoke." })).toBeFocused();
  expect((await call(page, "GET", `/api/vouchers/${id}`)).tokens).toEqual([]);
  await page.goto("/requests");
  await page.getByRole("switch", { name: "Show decided requests" }).click();
  const denied = page.getByRole("listitem").filter({ hasText: "Unstored release" });
  await expect(denied.getByText(/Denied when voucher was cancelled/)).toBeVisible();
  await denied.getByRole("link", { name: "View" }).click();
  await expect(page.getByText(/Cancelling your voucher denied this request/)).toBeVisible();
  await expect(page.getByText("Kynes signed the token and discarded it. This request has no token.")).toBeVisible();
  await expect(page.getByRole("link", { name: "voucher", exact: true })).toHaveAttribute("href", `/vouchers/${id}`);
  await expect(page.getByText(/Denied by voucher-unstored/)).toHaveCount(0);

  await start(page, "Stored release");
  await preview(page).click();
  const approvedVoucher = await openCreated(page);
  const issued = await issue(page, approvedVoucher.value, "stored-thread");
  expect(issued.status()).toBe(201);
  await page.goto("/requests");
  await page.getByRole("switch", { name: "Show decided requests" }).click();
  const approved = page.getByRole("listitem").filter({ hasText: "Stored release" });
  await expect(approved.getByText(/Approved by voucher/)).toBeVisible();
  await page.goto(`/requests/${(await issued.json()).id}`);
  await expect(page.getByText(/Your voucher approved this request/)).toBeVisible();
  await expect(page.getByRole("link", { name: "voucher", exact: true })).toHaveAttribute(
    "href",
    `/vouchers/${approvedVoucher.id}`,
  );
  await expect(page.getByText(/Approved by voucher-unstored/)).toHaveCount(0);
});

test("a refused cancellation leaves its consequences visible and requires a fresh confirmation", async ({ page }) => {
  await signIn(page, "refusal");
  await start(page, "Cancellation refusal");
  await preview(page).click();
  const { value, id } = await openCreated(page);
  await page.getByRole("link", { name: "View voucher" }).click();
  await page.getByRole("button", { name: "Cancel voucher", exact: true }).click();
  const dialog = cancelDialog(page);
  let sent = 0;
  await page.route(CANCELLATION, async (route) => {
    sent += 1;
    if (sent === 1) {
      await route.fulfill({ status: 403, json: { code: "wrong-origin", message: "This request was refused." } });
    } else await route.continue();
  });
  await dialog.getByRole("button", { name: "Cancel voucher only" }).click();
  const refusal = dialog.getByRole("alert");
  await expect(refusal).toContainText("The cancellation request failed. This request was refused.");
  await expect(refusal).toContainText("The latest reading shows the voucher is live.");
  await expect(refusal).toBeFocused();
  await expect(refusal).toBeInViewport();
  await expect(dialog.getByRole("button", { name: "Cancel voucher only" })).toBeDisabled();
  await expect(dialog.getByRole("button", { name: "Cancel and revoke" })).toBeDisabled();
  await dialog.getByRole("button", { name: "Cancel voucher only" }).dispatchEvent("click");
  expect(sent).toBe(1);
  expect((await call(page, "GET", `/api/vouchers/${id}`)).state).toBe("live");
  await checked(page, "voucher-cancel-refused");
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Cancel voucher", exact: true })).toBeFocused();
  expect((await issue(page, value, "last-use")).status()).toBe(201);
  await page.reload();
  await expect(page.getByText("Used up", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Revoke tokens", exact: true }).click();
  const revokeDialog = page.getByRole("alertdialog", { name: "Revoke tokens?" });
  await expect(revokeDialog.getByText("last-use")).toBeVisible();
  await revokeDialog.getByRole("button", { name: "Revoke tokens" }).click();
  await expect(page.getByRole("status").filter({ hasText: "1 token is revoked" })).toContainText("last-use");
  expect(sent).toBe(2);
});

function deferred<Value>() {
  let resolve!: (value: Value | PromiseLike<Value>) => void;
  const promise = new Promise<Value>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

const ME = /\/api\/me$/;

test("a failed preflight sends no create request and leaves the voucher form usable", async ({ page }) => {
  await signIn(page, "preflight");
  await start(page, "Preflight proof");
  await preview(page).click();
  await expect(page.getByRole("heading", { name: "Voucher preview" })).toBeVisible();
  let createdRequests = 0;
  page.on("request", (request) => {
    if (CREATION.test(request.url()) && request.method() === "POST") createdRequests += 1;
  });
  await page.route(ME, (route) => route.abort("connectionreset"), { times: 1 });
  await create(page).click();
  const failure = page.getByRole("alert").filter({ hasText: "The request was never sent" });
  await expect(failure).toBeFocused();
  expect(createdRequests).toBe(0);
  await expect(page.getByLabel("Label", { exact: true })).toBeEnabled();
  await expect(create(page)).toBeEnabled();
  await openCreated(page);
  expect(createdRequests).toBe(1);
});

test("an unavailable session read after HTTP 201 leaves the received text visible", async ({ page }) => {
  await signIn(page, "read-failed");
  await start(page, "Already created");
  await preview(page).click();
  await page.route(
    CREATION,
    async (route) => {
      const response = await route.fetch();
      await page.route(ME, (read) => read.fulfill({ status: 502, json: { code: "unavailable" } }), { times: 1 });
      await route.fulfill({ response });
    },
    { times: 1 },
  );
  await openCreated(page);
  await expect(page.getByText(/including View voucher, the navigation links/)).toBeVisible();
  await expect(page.getByText(/voucher stays live within its limits/)).toBeVisible();
});

test("leaving a pending creation reports the live voucher without displaying its text", async ({ page }) => {
  await signIn(page, "left");
  await start(page, "Left while creating");
  await preview(page).click();
  const held = deferred<void>();
  const released = deferred<void>();
  await page.route(
    CREATION,
    async (route) => {
      const answer = await route.fetch();
      expect(answer.status()).toBe(201);
      held.resolve();
      await released.promise;
      await route.fulfill({ response: answer });
    },
    { times: 1 },
  );
  await create(page).click();
  await held.promise;
  try {
    await page.getByRole("navigation", { name: "Main" }).getByRole("link", { name: "Tokens", exact: true }).click();
    await expect(heading(page, "Tokens")).toBeVisible();
  } finally {
    released.resolve();
  }
  const notice = page.getByText("The voucher you left is live and its text is gone.").locator("..");
  await expect(notice).toBeVisible();
  await expect(text(page)).toHaveCount(0);
  await page.getByRole("link", { name: "View voucher", exact: true }).click();
  await expect(heading(page, "Left while creating")).toBeVisible();
  await expect(text(page)).toHaveCount(0);
});

test("leaving a pending creation with a lost reply links to all vouchers", async ({ page }) => {
  await signIn(page, "left-unanswered");
  await start(page, "Left without an answer");
  await preview(page).click();
  const held = deferred<void>();
  const released = deferred<void>();
  await page.route(
    CREATION,
    async (route) => {
      expect((await route.fetch()).status()).toBe(201);
      held.resolve();
      await released.promise;
      await route.abort("connectionreset");
    },
    { times: 1 },
  );
  await create(page).click();
  await held.promise;
  try {
    await page.getByRole("navigation", { name: "Main" }).getByRole("link", { name: "Tokens", exact: true }).click();
    await expect(heading(page, "Tokens")).toBeVisible();
  } finally {
    released.resolve();
  }
  await expect(page.getByText("The voucher you left may have been created.")).toBeVisible();
  await page.getByRole("link", { name: "See all vouchers" }).click();
  await expect(page.getByRole("switch", { name: "Show all vouchers" })).toBeChecked();
  await expect(page.getByRole("link", { name: /Left without an answer/ })).toBeVisible();
  await expect(text(page)).toHaveCount(0);
});

test("a pending creation is refused when the session changes after the page check", async ({ page, context }) => {
  await signIn(page, "new-operator");
  await signIn(page, "old-operator");
  await start(page, "Old operator's draft");
  await preview(page).click();
  await expect(page.getByRole("heading", { name: "Voucher preview" })).toBeVisible();
  const entered = deferred<string | null>();
  const released = deferred<void>();
  const refused = deferred<number>();
  await page.exposeFunction("holdVoucherCreation", (operator: string | null) => {
    entered.resolve(operator);
    return released.promise;
  });
  await page.evaluate(() => {
    const send = window.fetch.bind(window);
    window.fetch = async (input, init) => {
      if (input === "/api/vouchers" && init?.method === "POST") {
        await Reflect.get(window, "holdVoucherCreation")(new Headers(init.headers).get("Kynes-Operator"));
      }
      return send(input, init);
    };
  });
  await page.route(
    CREATION,
    async (route) => {
      const answer = await route.fetch();
      const body = await answer.json();
      expect(body.code).toBe("operator-changed");
      expect(body.text).toBeUndefined();
      refused.resolve(answer.status());
      await route.fulfill({ response: answer });
    },
    { times: 1 },
  );
  await create(page).click();
  try {
    expect(await entered.promise).toBe("voucher-old-operator");
    await context.request.get("/dev/sign-in?operator=voucher-new-operator");
  } finally {
    released.resolve();
  }
  expect(await refused.promise).toBe(412);
  await expect(page.getByText("Signed in as voucher-new-operator")).toBeVisible();
  await expect(text(page)).toHaveCount(0);
  expect((await call(page, "GET", "/api/vouchers?state=all")).vouchers).toEqual([]);
  await signInAs(page, "voucher-old-operator");
  expect((await call(page, "GET", "/api/vouchers?state=all")).vouchers).toEqual([]);
});

test("the keypair notice comes first and the draft survives following its link", async ({ page, context }) => {
  await signInAs(page, "voucher-needs-key");
  await page.goto("/vouchers/new");
  const notice = page.getByRole("alert").filter({ hasText: "Create a keypair to issue vouchers" });
  await expect(notice).toBeInViewport();
  await page.getByLabel("Label", { exact: true }).fill("Keep this draft");
  await preview(page).click();
  await expect(create(page)).toBeDisabled();
  await expect(create(page)).toHaveAccessibleDescription(/Create your keypair/);
  const opened = context.waitForEvent("page");
  await notice.getByRole("link", { name: /Create your keypair/ }).click();
  const keys = await opened;
  try {
    await keys.getByRole("button", { name: "Create keypair" }).click();
    await expect(keys.getByRole("heading", { name: "Your public key" })).toBeVisible();
  } finally {
    await keys.close();
  }
  await page.bringToFront();
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(notice).toHaveCount(0);
  await expect(page.getByLabel("Label", { exact: true })).toHaveValue("Keep this draft");
  await expect(create(page)).toBeEnabled();
});

test("a held cancellation reply times out and its committed revocation is shown", async ({ page }) => {
  await signIn(page, "timeout");
  await start(page, "Held cancellation");
  await page.getByLabel("Most tokens it yields").fill("2");
  await preview(page).click();
  const { value } = await openCreated(page);
  await page.getByRole("link", { name: "View voucher" }).click();
  expect((await issue(page, value, "held-reply-thread")).status()).toBe(201);
  await page.getByRole("button", { name: "Cancel voucher", exact: true }).click();
  const dialog = cancelDialog(page);
  await page.route(
    CANCELLATION,
    async (route) => {
      expect((await route.fetch()).status()).toBe(200);
      // Keep the browser waiting for the reply even though the service committed.
    },
    { times: 1 },
  );
  await dialog.getByRole("button", { name: "Cancel and revoke" }).click();
  const result = page.getByRole("status").filter({ hasText: "1 token is revoked" });
  await expect(result).toContainText("held-reply-thread", { timeout: 15_000 });
  await expect(result).toBeFocused();
  await expect(dialog).toHaveCount(0);
});

test("a held cancellation preflight is aborted and reopening starts a fresh read", async ({ page }) => {
  await signIn(page, "cancel-preflight");
  await start(page, "Unsent cancellation");
  await preview(page).click();
  const { id } = await openCreated(page);
  await page.getByRole("link", { name: "View voucher" }).click();
  await page.getByRole("button", { name: "Cancel voucher", exact: true }).click();
  let sent = 0;
  page.on("request", (request) => {
    if (CANCELLATION.test(request.url())) sent += 1;
  });
  const release = deferred<void>();
  let reads = 0;
  await page.route(ME, async (route) => {
    reads += 1;
    if (reads === 1) await release.promise;
    await route.continue().catch(() => {});
  });
  const aborted = page.waitForEvent("requestfailed", {
    predicate: (request) => ME.test(request.url()),
    timeout: 15_000,
  });
  const dialog = cancelDialog(page);
  try {
    await dialog.getByRole("button", { name: "Cancel voucher only" }).click();
    const failure = dialog.getByRole("alert");
    await expect(failure).toContainText("The request was never sent.", { timeout: 12_000 });
    await expect(failure).toBeFocused();
    expect((await aborted).failure()).toBeTruthy();
    expect(sent).toBe(0);
    expect((await call(page, "GET", `/api/vouchers/${id}`)).state).toBe("live");

    await dialog.getByRole("button", { name: "Back to voucher" }).click();
    await page.getByRole("button", { name: "Cancel voucher", exact: true }).click();
    await dialog.getByRole("button", { name: "Cancel voucher only" }).click();
    await expect(page.getByRole("status").filter({ hasText: "Voucher cancelled" })).toBeFocused();
    expect(reads).toBe(2);
    expect(sent).toBe(1);
  } finally {
    release.resolve();
  }
  expect((await call(page, "GET", `/api/vouchers/${id}`)).state).toBe("cancelled");
});

test("a proxy error after committed revocation shows the confirmed result", async ({ page }) => {
  await signIn(page, "cancel-proxy-error");
  await start(page, "Committed before proxy error");
  await page.getByLabel("Most tokens it yields").fill("3");
  await preview(page).click();
  const { value, id } = await openCreated(page);
  for (const subject of ["first-revoked-thread", "second-revoked-thread"]) {
    expect((await issue(page, value, subject)).status()).toBe(201);
  }
  await page.getByRole("link", { name: "View voucher" }).click();
  await page.getByRole("button", { name: "Cancel voucher", exact: true }).click();
  let sent = 0;
  await page.route(CANCELLATION, async (route) => {
    sent += 1;
    expect((await route.fetch()).status()).toBe(200);
    await route.fulfill({ status: 504, body: "Gateway Timeout" });
  });
  const dialog = cancelDialog(page);
  await dialog.getByRole("button", { name: "Cancel and revoke" }).click();
  const result = page.getByRole("status").filter({ hasText: "Kynes found the voucher cancelled" });
  await expect(result).toBeFocused();
  await expect(result).toContainText("2 tokens are revoked.");
  await expect(result).toContainText("first-revoked-thread");
  await expect(result).toContainText("second-revoked-thread");
  await expect(dialog).toHaveCount(0);
  await expect(page.getByText(/try again/i)).toHaveCount(0);
  const stored = await call(page, "GET", `/api/vouchers/${id}`);
  expect(stored.state).toBe("cancelled");
  expect(stored.tokens.map(({ state }: { state: string }) => state)).toEqual(["revoked", "revoked"]);
  expect(sent).toBe(1);
});

test("a cancellation error names the failure the service returned", async ({ page }) => {
  await signIn(page, "cancel-storage-error");
  await start(page, "Cannot cancel");
  await preview(page).click();
  await openCreated(page);
  await page.getByRole("link", { name: "View voucher" }).click();
  await page.getByRole("button", { name: "Cancel voucher", exact: true }).click();
  await page.route(CANCELLATION, (route) =>
    route.fulfill({ status: 503, json: { code: "storage-unavailable", message: "Service unavailable." } }),
  );
  const dialog = cancelDialog(page);
  await dialog.getByRole("button", { name: "Cancel and revoke" }).click();
  const failure = dialog.getByRole("alert");
  await expect(failure).toContainText("The cancellation request failed. Kynes cannot reach its database right now.");
  await expect(failure).toContainText("The latest reading shows the voucher is live.");
  await expect(failure).not.toContainText("No answer came from Kynes.");
  await expect(failure).toBeFocused();
});

test("closing an unanswered cancellation marks the old reading and checks again", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 664 });
  await signIn(page, "cancel-refresh");
  await start(page, "Check after cancellation");
  await preview(page).click();
  const { id } = await openCreated(page);
  await page.getByRole("link", { name: "View voucher" }).click();
  await page.getByRole("button", { name: "Cancel voucher", exact: true }).click();
  let dropReads = false;
  const refreshed = deferred<void>();
  const release = deferred<void>();
  await page.route(`**/api/vouchers/${id}`, async (route) => {
    if (dropReads) {
      await route.abort("connectionreset");
    } else {
      refreshed.resolve();
      await release.promise;
      await route.continue().catch(() => {});
    }
  });
  await page.route(CANCELLATION, async (route) => {
    expect((await route.fetch()).status()).toBe(200);
    dropReads = true;
    await route.abort("connectionreset");
  });
  const dialog = cancelDialog(page);
  await dialog.getByRole("button", { name: "Cancel and revoke" }).click();
  const failure = dialog.getByRole("alert");
  await expect(failure).toContainText("No answer came from Kynes.");
  await expect(failure).toContainText("The voucher's current state could not be checked.");
  await expect(failure).toBeFocused();
  await expect(failure).toBeInViewport({ ratio: 1 });
  const back = dialog.getByRole("button", { name: "Back to voucher" });
  await expect(back).toBeInViewport({ ratio: 1 });
  await checkVoucherSizes(page, "no-cancellation-answer", async () => {
    await expect(back).toBeInViewport({ ratio: 1 });
  });
  try {
    dropReads = false;
    await back.click();
    await expect(dialog).toHaveCount(0);
    await expect(page.getByText("Showing the last reading.", { exact: false })).toBeVisible();
    await refreshed.promise;
  } finally {
    release.resolve();
  }
  await expect(page.getByText("Cancelled", { exact: true }).first()).toBeVisible();
  await expect(page.getByText("Showing the last reading.", { exact: false })).toHaveCount(0);
});

async function tabTo(page: Page, target: Locator) {
  for (let tab = 0; tab < 40; tab += 1) {
    if (await target.evaluate((element) => element === document.activeElement)) return;
    await page.keyboard.press("Tab");
  }
  await expect(target).toBeFocused();
}

for (const [width, height] of [
  [390, 664],
  [320, 568],
]) {
  test(`voucher actions stay in place at ${width} px as the confirmation grows`, async ({ page }) => {
    test.slow();
    await page.setViewportSize({ width, height });
    await page.emulateMedia({ reducedMotion: "reduce" });
    await signIn(page, `fixed-footer-${width}`);
    await start(page, "Stable voucher actions");
    await page.getByLabel("Most tokens it yields").fill("101");
    await preview(page).click();
    const { value } = await openCreated(page);
    await page.getByRole("link", { name: "View voucher" }).click();
    const open = page.getByRole("button", { name: "Cancel voucher", exact: true });
    const dialog = cancelDialog(page);
    const confirmation = dialog.getByRole("region", { name: "Voucher confirmation" });
    const rows = dialog.getByRole("region", { name: "Threads and their tokens" }).getByRole("listitem");
    const back = dialog.getByRole("button", { name: "Back to voucher" });
    const revoke = dialog.getByRole("button", { name: "Cancel and revoke" });
    const actions = [back, dialog.getByRole("button", { name: "Cancel voucher only" }), revoke];
    const boxes = () => Promise.all(actions.map((action) => action.boundingBox()));
    const subject = (index: number) =>
      `thread:delegated-task:command%3Amcp%3A79e44f96-74a8-4adf-8227-51371b885281%3Adelegate-task%3A${index}`;
    let issued = 0;
    let initial: Awaited<ReturnType<typeof boxes>> | undefined;
    for (const count of [1, 3, 12, 100]) {
      while (issued < count) {
        expect((await issue(page, value, subject(issued))).status()).toBe(201);
        issued += 1;
      }
      await open.click();
      for (const action of actions) await expect(action).toBeInViewport({ ratio: 1 });
      await expect(back).toBeFocused();
      await expect(rows).toHaveCount(count);
      await dialog.evaluate(async (element) => {
        await Promise.all(element.getAnimations().map((animation) => animation.finished));
      });
      initial ??= await boxes();
      expect(await boxes()).toEqual(initial);
      if (count === 100 && process.env.KYNES_SCREENSHOTS) {
        await page.screenshot({
          path: `${process.env.KYNES_SCREENSHOTS}/voucher-fixed-footer-${width}-opening.png`,
          animations: "disabled",
        });
      }

      if (count >= 3) {
        await tabTo(page, confirmation);
        await page.keyboard.press("End");
        await expect(rows.last()).toBeInViewport({ ratio: 1 });
        await expect(rows.nth(-2)).toBeInViewport({ ratio: 1 });
        await expect(rows.nth(-3)).toBeInViewport();
        expect(await boxes()).toEqual(initial);
      }
      if (process.env.KYNES_SCREENSHOTS) {
        await page.screenshot({
          path: `${process.env.KYNES_SCREENSHOTS}/voucher-fixed-footer-${width}-${count}.png`,
          animations: "disabled",
        });
      }
      if (count < 100) await back.click();
    }

    await revoke.hover();
    expect((await issue(page, value, subject(issued))).status()).toBe(201);
    await expect(rows).toHaveCount(101, { timeout: 8_000 });
    expect(await boxes()).toEqual(initial);
    expect(await revoke.evaluate((element) => element.matches(":hover"))).toBe(true);
    await page.mouse.down();
    await page.mouse.up();
    await expect(page.getByRole("status").filter({ hasText: "101 tokens are revoked." })).toBeFocused();
  });
}

test("a phone keyboard operator revokes all tokens while a script keeps using the voucher", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 664 });
  await page.emulateMedia({ reducedMotion: "reduce" });
  await signIn(page, "live-leak-keyboard");
  await start(page, "Leaked voucher rehearsal");
  await page.getByLabel("Most tokens it yields").fill("");
  await preview(page).click();
  const { value, id } = await openCreated(page);
  await page.getByRole("link", { name: "View voucher" }).click();
  const capture = async (step: string) => {
    if (process.env.KYNES_SCREENSHOTS) {
      await page.screenshot({
        path: `${process.env.KYNES_SCREENSHOTS}/voucher-keyboard-leak-${step}.png`,
        animations: "disabled",
      });
    }
  };
  const issued: string[] = [];
  let running = true;
  const traffic = (async () => {
    while (running) {
      const subject = `rehearsal-thread-${issued.length + 1}`;
      const reply = await issue(page, value, subject);
      if (reply.status() === 403) return (await reply.json()).code;
      expect(reply.status()).toBe(201);
      // A use that the cancellation overtakes while its token is being signed is accepted, and answered as denied.
      const { status } = await reply.json();
      if (status === "denied") continue;
      expect(status).toBe("approved");
      issued.push(subject);
      await delay(100);
    }
  })();
  let atConfirmation = 0;
  let atClick = 0;
  try {
    await expect.poll(() => issued.length).toBeGreaterThanOrEqual(3);
    const open = page.getByRole("button", { name: "Cancel voucher", exact: true });
    await tabTo(page, open);
    await capture("1-focused-trigger");
    await page.keyboard.press("Enter");
    const dialog = cancelDialog(page);
    const back = dialog.getByRole("button", { name: "Back to voucher" });
    const revoke = dialog.getByRole("button", { name: "Cancel and revoke" });
    await expect(back).toBeFocused();
    await expect(revoke).toBeInViewport({ ratio: 1 });
    atConfirmation = issued.length;
    const nextSubject = `rehearsal-thread-${atConfirmation + 1}`;
    await expect(dialog.getByText(nextSubject, { exact: true })).toBeAttached({ timeout: 8_000 });
    await capture("2-confirmation-during-issuance");

    // Let a real use through after the operator activates the action and before cancellation commits.
    await page.route(
      CANCELLATION,
      async (route) => {
        atClick = issued.length;
        await expect.poll(() => issued.length).toBeGreaterThan(atClick);
        await capture("3-revocation-in-flight");
        await route.continue();
      },
      { times: 1 },
    );
    await tabTo(page, revoke);
    await page.keyboard.press("Enter");
    expect(await traffic).toBe("voucher-cancelled");
    expect(issued.length).toBeGreaterThan(atClick);
    const result = page.getByRole("status").filter({ hasText: `${issued.length} tokens are revoked.` });
    await expect(result).toBeFocused();
    await expect(result.getByText("Voucher cancelled", { exact: true })).toBeInViewport();
    for (const subject of issued) await expect(result.getByText(subject, { exact: true })).toHaveCount(1);
    const stored = await call(page, "GET", `/api/vouchers/${id}`);
    expect(stored.state).toBe("cancelled");
    expect(stored.tokens).toHaveLength(issued.length);
    expect(stored.tokens.every(({ state }: { state: string }) => state === "revoked")).toBe(true);
    await capture("4-focused-result");
    if (process.env.KYNES_SCREENSHOTS) {
      console.log(
        `Keyboard rehearsal: ${atConfirmation} issued at opening, ${atClick} when activating revocation, ${issued.length} revoked, next use refused as voucher-cancelled.`,
      );
    }
  } finally {
    running = false;
    await traffic;
  }
});

test("at 390 px a keyboard operator hands over a voucher and sees the result of stopping a leak", async ({ page }) => {
  test.slow();
  await page.setViewportSize({ width: 390, height: 844 });
  await signIn(page, "phone");
  await page.goto("/vouchers");
  await tabTo(page, page.getByRole("link", { name: "New voucher" }));
  await page.keyboard.press("Enter");
  const label = page.getByLabel("Label", { exact: true });
  await tabTo(page, label);
  await page.keyboard.type("Phone release");
  const count = page.getByLabel("Most tokens it yields");
  await tabTo(page, count);
  await page.keyboard.press("Control+A");
  await page.keyboard.type("13");
  await tabTo(page, preview(page));
  await page.keyboard.press("Enter");
  await expect(page.getByRole("heading", { name: "Voucher preview" })).toBeFocused();
  const summary = page.getByRole("region", { name: "Voucher preview" });
  await expect(summary.getByRole("term")).toHaveText(["Label", "Grants", "Expires", "Voucher limits"]);
  await expect(summary.getByText(/You are about to approve tokens/)).toBeVisible();
  await expect(page.getByText(/Holders can pass delegable authority on without using the voucher again/)).toBeVisible();
  await checkVoucherSizes(page, "preview", async () => {
    await summary.getByRole("heading").evaluate((element) => element.scrollIntoView({ block: "start" }));
    await expect(summary.getByRole("term").first()).toBeInViewport();
  });
  await tabTo(page, create(page));
  await page.keyboard.press("Enter");
  await expect(heading(page, "Voucher created")).toBeFocused();
  await expect(page.getByText(/including View voucher, the navigation links/)).toBeVisible();
  await checkVoucherSizes(
    page,
    "copy",
    async (width) => {
      await page.evaluate(() => window.scrollTo(0, 0));
      const warning = page.getByText("Copy the voucher before leaving", { exact: true });
      expect(await warning.evaluate((element) => element.scrollHeight <= element.clientHeight)).toBe(true);
      if (width >= 390) {
        await expect(text(page)).toBeInViewport({ ratio: 1 });
        await expect(copy(page)).toBeInViewport({ ratio: 1 });
      }
    },
    [text(page)],
  );
  const value = await text(page).innerText();
  await checked(page, "voucher-keyboard-handoff", true);
  await tabTo(page, copy(page));
  await page.keyboard.press("Enter");
  expect(await page.evaluate(async (secret) => (await navigator.clipboard.readText()) === secret, value)).toBe(true);
  await page.evaluate(() => navigator.clipboard.writeText(""));
  await tabTo(page, page.getByRole("link", { name: "View voucher" }));
  await page.keyboard.press("Enter");
  await expect(heading(page, "Phone release")).toBeVisible();
  await noTextLeft(page, value);

  const subjects = Array.from(
    { length: 12 },
    (_, index) =>
      `thread:delegated-task:command%3Amcp%3A79e44f96-74a8-4adf-8227-51371b885281%3Adelegate-task%3A${index}`,
  );
  for (const subject of subjects) {
    expect((await issue(page, value, subject)).status()).toBe(201);
  }
  await tabTo(page, page.getByRole("button", { name: "Cancel voucher", exact: true }));
  await page.keyboard.press("Enter");
  const dialog = cancelDialog(page);
  await expect(dialog.getByRole("button", { name: "Back to voucher" })).toBeFocused();
  const threads = dialog.getByRole("region", { name: "Threads and their tokens" });
  await expect(threads.getByRole("listitem")).toHaveCount(12);
  expect(await threads.evaluate((element) => element.scrollHeight)).toBe(
    await threads.evaluate((element) => element.clientHeight),
  );
  await checkVoucherSizes(page, "confirmation", async () => {
    await expect(dialog.getByRole("button", { name: "Back to voucher" })).toBeInViewport({ ratio: 1 });
  });
  await checked(page, "voucher-keyboard-confirmation");
  const confirmation = dialog.getByRole("region", { name: "Voucher confirmation" });
  await tabTo(page, confirmation);
  await page.keyboard.press("End");
  await expect.poll(() => confirmation.evaluate((element) => element.scrollTop)).toBeGreaterThan(0);
  await expect(threads.getByRole("listitem").last()).toBeInViewport();
  await tabTo(page, dialog.getByRole("button", { name: "Cancel and revoke" }));
  await page.keyboard.press("Enter");
  const result = page.getByRole("status").filter({ hasText: "12 tokens are revoked" });
  await expect(result).toBeFocused();
  const resultTitle = result.getByText("Voucher cancelled", { exact: true });
  await expect(resultTitle).toBeInViewport();
  for (const subject of subjects) await expect(result).toContainText(subject);
  await checkVoucherSizes(page, "result", async () => {
    await result.evaluate((element) => element.scrollIntoView({ block: "start" }));
    await expect(resultTitle).toBeInViewport();
  });
  await checked(page, "voucher-keyboard-result");
  expect((await issue(page, value, "post-cancellation-use")).status()).toBe(403);
});
