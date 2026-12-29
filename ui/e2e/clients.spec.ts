import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { type BrowserContext, expect, type Page, test } from "@playwright/test";
import { enroll, fingerprintOf, newKey, publicKeyLine, submitRequest } from "./agent";
import { checkView } from "./check";
import { call, signedIn } from "./session";

// The Clients view: which CAs and which individual keys the operators trust. The list is shared, so each test removes the CAs it leaves.

let origin = "";
let context: BrowserContext;
let page: Page;

test.beforeEach(async ({ browser, baseURL }) => {
  origin = baseURL ?? "";
  ({ context, page } = await signedIn(browser, origin, "grace"));
});

test.afterEach(async () => {
  await page.unrouteAll({ behavior: "ignoreErrors" });
  const { "client-cas": cas } = await call(page, "GET", "/api/client-cas");
  for (const { id } of cas) await call(page, "DELETE", `/api/client-cas/${id}`);
  await context.close();
});

const unique = (name: string) => `${name}-${Math.random().toString(36).slice(2, 8)}`;
const open = async () => {
  await page.getByRole("navigation", { name: "Main" }).getByRole("link", { name: "Clients" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Clients" })).toBeVisible();
};
const caItem = (label: string) =>
  page.getByRole("list", { name: "Trusted CAs" }).getByRole("listitem", { name: label, exact: true });
/** The keys of one group that show `fingerprint`, which tells apart two of the same name. */
const keyItem = (group: "Pending" | "Approved" | "Revoked", fingerprint: string) =>
  page
    .getByRole("list", { name: `${group} keys` })
    .getByRole("listitem")
    .filter({ hasText: fingerprint });
const dialog = () => page.getByRole("alertdialog");
const clipboard = () => page.evaluate(() => navigator.clipboard.readText());
/** The entry that the service holds for the key, if any. */
const held = async (fingerprint: string) =>
  (await call(page, "GET", "/api/client-keys"))["client-keys"].find(
    (key: { fingerprint: string }) => key.fingerprint === fingerprint,
  );
const waiting = async (label?: string) => {
  const key = newKey();
  const answer = await enroll(page.request, origin, key, label);
  expect(answer.status()).toBe(201);
  return { id: (await answer.json()).id as string, line: publicKeyLine(key), fingerprint: fingerprintOf(key) };
};

/** Serves a CA's public key on a loopback address, which the development service takes in place of HTTPS. */
async function serveKey(serving: { text: string; status: number }): Promise<{ server: Server; url: string }> {
  const server = createServer((_, answer) => {
    answer.statusCode = serving.status;
    answer.end(serving.text);
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  return { server, url: `http://127.0.0.1:${(server.address() as AddressInfo).port}/ca` };
}

test("an operator trusts a CA by its pasted key, and removes it", async () => {
  await open();
  await expect(page.getByText("No CA is trusted.")).toBeVisible();
  await expect(page.getByText("No key is waiting.")).toBeVisible();
  await checkView(page, "clients-first-use");

  const key = newKey();
  const label = unique("Workspace CA");
  await page.getByRole("link", { name: "Add CA" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Add CA" })).toBeFocused();
  await expect(page).toHaveTitle("Add CA · Kynes");

  // What is missing shows at each field, and the first takes the focus.
  await page.getByRole("button", { name: "Add CA" }).click();
  await expect(page.getByLabel("Label", { exact: true })).toBeFocused();
  await expect(page.getByText("Paste the CA's OpenSSH public key.")).toBeVisible();
  await page.getByLabel("Label", { exact: true }).fill(label);
  await page.getByLabel("OpenSSH public key").fill("ssh-ed25519 nonsense");
  // A line that is not one name is refused whole: it allows neither the names in it nor any name.
  for (const line of ["build box", ","]) {
    await page.getByLabel("Allowed principals").fill(line);
    await page.getByRole("button", { name: "Add CA" }).click();
    await expect(page.getByLabel("Allowed principals")).toBeFocused();
    await expect(page.getByText(`“${line}” cannot be a client's name.`)).toBeVisible();
  }
  expect(await call(page, "GET", "/api/client-cas")).toEqual({ "client-cas": [] });
  await page.getByLabel("Allowed principals").fill("build-box\ntools");
  await page.getByRole("button", { name: "Add CA" }).click();
  // The service checks the key.
  await expect(page.getByLabel("OpenSSH public key")).toHaveAttribute("aria-invalid", "true");
  await expect(page.getByLabel("OpenSSH public key")).toBeFocused();
  await expect(page.getByText("The key's base64 does not hold a public key")).toBeVisible();
  await checkView(page, "add-ca-rejected");

  await page.getByLabel("OpenSSH public key").fill(`${publicKeyLine(key)} ca@example\n`);
  await page.getByRole("button", { name: "Add CA" }).click();
  await expect(page).toHaveURL(/\/clients$/);
  const item = caItem(label);
  await expect(item).toContainText("SourcePasted public key");
  await expect(item).toContainText(fingerprintOf(key));
  await expect(item.getByText(publicKeyLine(key), { exact: true })).toBeVisible();
  await expect(item).toContainText("Allowed principalsbuild-box, tools");
  await expect(item).toContainText(/Added.*by grace/);
  await expect(item).not.toContainText("Last fetched");
  await expect(item.getByRole("button", { name: "Refresh" })).toHaveCount(0);
  await item.getByRole("button", { name: "Copy fingerprint" }).click();
  expect(await clipboard()).toBe(fingerprintOf(key));

  // The same key again is refused at the field.
  await page.getByRole("link", { name: "Add CA" }).click();
  await page.getByLabel("Label", { exact: true }).fill("Again");
  await page.getByLabel("OpenSSH public key").fill(publicKeyLine(key));
  await page.getByRole("button", { name: "Add CA" }).click();
  await expect(page.getByText("Another client CA has this public key or this URL.")).toBeVisible();
  await page.getByRole("link", { name: "Back to clients" }).click();

  await item.getByRole("button", { name: "Remove" }).click();
  await expect(dialog()).toContainText(`Remove ${label}?`);
  await expect(dialog()).toContainText(fingerprintOf(key));
  await expect(dialog().getByRole("button", { name: "Cancel" })).toBeFocused();
  await checkView(page, "clients-remove-ca");
  await page.keyboard.press("Escape");
  await expect(item.getByRole("button", { name: "Remove" })).toBeFocused();
  await item.getByRole("button", { name: "Remove" }).click();
  await dialog().getByRole("button", { name: "Remove CA" }).click();
  await expect(item).toHaveCount(0);
  await expect(page.getByText("No CA is trusted.")).toBeVisible();
  expect(await call(page, "GET", "/api/client-cas")).toEqual({ "client-cas": [] });
});

test("an operator trusts a CA by its URL and refreshes it, and a failed fetch keeps the key", async () => {
  const [first, second] = [newKey(), newKey()];
  const serving = { text: publicKeyLine(first), status: 500 };
  const { server, url } = await serveKey(serving);
  const label = unique("OpenBao CA");
  await page.goto("/clients/add-ca");
  await page.getByLabel("Label", { exact: true }).fill(label);
  await page.getByRole("radio", { name: "Fetch it from a URL" }).click();
  await expect(page.getByRole("alert")).toContainText("Trusting a URL accepts future keys");
  await page.getByLabel("HTTPS URL").fill("http://ca.example.com/key");
  await page.getByRole("button", { name: "Add CA" }).click();
  await expect(page.getByText("starts with https:// and names a host")).toBeVisible();
  await page.getByLabel("HTTPS URL").fill(url);
  await page.getByRole("button", { name: "Add CA" }).click();
  await expect(page.getByText("Kynes could not fetch a public key from the URL.")).toBeVisible();
  await expect(page.getByLabel("HTTPS URL")).toBeFocused();
  await checkView(page, "add-ca-url");

  serving.status = 200;
  await page.getByRole("button", { name: "Add CA" }).click();
  const item = caItem(label);
  await expect(item).toContainText(`Source${url}`);
  await expect(item).toContainText(fingerprintOf(first));
  await expect(item).toContainText("Allowed principalsAny");
  await expect(item).toContainText("Last fetched");

  await item.getByRole("button", { name: "Refresh" }).click();
  await expect(page.getByText("It is the same key.")).toBeVisible();
  serving.text = publicKeyLine(second);
  await item.getByRole("button", { name: "Refresh" }).click();
  await expect(item).toContainText(fingerprintOf(second));
  await expect(page.getByText("It is a new key, and the old one stopped working.")).toBeVisible();
  await expect(item).not.toContainText(fingerprintOf(first));

  serving.status = 503;
  await item.getByRole("button", { name: "Refresh" }).click();
  await expect(item.getByRole("alert")).toContainText("The key was not fetched, so the one above stays trusted");
  await expect(item).toContainText(fingerprintOf(second));
  await waiting("build-box");
  await page.reload();
  await item.getByRole("button", { name: "Refresh" }).click();
  await expect(item.getByRole("alert")).toBeVisible();
  await checkView(page, "clients");
  serving.status = 200;
  await item.getByRole("button", { name: "Refresh" }).click();
  // The alert goes when the refresh starts, so its result says that it is over.
  await expect(page.getByText("It is the same key.")).toBeVisible();
  await expect(item.getByRole("alert")).toHaveCount(0);

  // A CA that another operator removed meanwhile leaves the list.
  const { "client-cas": cas } = await call(page, "GET", "/api/client-cas");
  await call(page, "DELETE", `/api/client-cas/${cas[0].id}`);
  await item.getByRole("button", { name: "Refresh" }).click();
  await expect(page.getByText("Another operator removed this CA.")).toBeVisible();
  await expect(item).toHaveCount(0);
  server.close();
});

test("an operator approves a key under the name it proposed, and revokes it for good", async () => {
  const name = unique("build-box");
  const { line, fingerprint } = await waiting(name);
  await open();
  const pending = keyItem("Pending", fingerprint);
  await expect(pending.getByRole("heading")).toContainText(`${name}Proposed name, not verified`);
  await expect(pending.getByText(line, { exact: true })).toBeVisible();
  await expect(pending).toContainText("Enrolled");
  await expect(page.getByText("compare its fingerprint with the one on the host")).toBeVisible();
  await pending.getByRole("button", { name: "Copy fingerprint" }).click();
  expect(await clipboard()).toBe(fingerprint);
  await expect(pending.getByLabel("Label")).toHaveValue(name);
  await pending.getByRole("button", { name: "Approve" }).click();

  const approved = keyItem("Approved", fingerprint);
  await expect(approved.getByRole("heading")).toHaveText(name);
  await expect(approved).toContainText(/Approved.*by grace/);
  await expect(pending).toHaveCount(0);
  expect(await held(fingerprint)).toMatchObject({ status: "approved", label: name, "approved-by": "grace" });

  await approved.getByRole("button", { name: "Revoke" }).click();
  await expect(dialog()).toContainText(`Revoke the key of ${name}?`);
  await expect(dialog()).toContainText("Revoking is permanent.");
  await expect(dialog()).toContainText("Tokens that were already issued stay valid.");
  await expect(dialog()).toContainText(fingerprint);
  await expect(dialog().getByRole("button", { name: "Cancel" })).toBeFocused();
  await checkView(page, "clients-revoke-key");
  await dialog().getByRole("button", { name: "Cancel" }).click();
  await expect(approved).toBeVisible();
  await approved.getByRole("button", { name: "Revoke" }).click();
  await dialog().getByRole("button", { name: "Revoke key" }).click();
  const revoked = keyItem("Revoked", fingerprint);
  await expect(revoked).toContainText(/Approved.*by grace.*Revoked.*by grace/);
  await expect(revoked.getByRole("button")).toHaveText([/Copy fingerprint/]);
  expect(await held(fingerprint)).toMatchObject({ status: "revoked", "revoked-by": "grace" });
});

test("an operator gives a key another name than it proposed, and a name that cannot be one is refused", async () => {
  const { id, fingerprint } = await waiting("proposed");
  const unnamed = await waiting();
  await open();
  const pending = keyItem("Pending", fingerprint);
  const label = pending.getByLabel("Label");
  let approvals = 0;
  page.on("request", (request) => {
    if (request.url().endsWith("/approve")) approvals += 1;
  });
  for (const wrong of ["Build Box", "a".repeat(64), ""]) {
    await label.fill(wrong);
    await pending.getByRole("button", { name: "Approve" }).click();
    await expect(label).toHaveAttribute("aria-invalid", "true");
    await expect(label).toBeFocused();
  }
  expect(approvals).toBe(0);
  await expect(keyItem("Pending", unnamed.fingerprint).getByRole("heading")).toHaveText("No name proposed");
  await label.fill("Build Box");
  await label.press("Enter");
  await expect(pending).toContainText("Use 1 to 63 lower-case letters");
  await checkView(page, "clients-invalid-label");

  // The service has the last word: its own refusal of a label, for a request that the interface let through, shows at the field too.
  const path = `**/api/client-keys/${id}/approve`;
  await page.route(path, (route) => route.continue({ postData: JSON.stringify({ label: "Build Box" }) }), { times: 1 });
  const name = unique("renamed");
  await label.fill(name);
  const refused = page.waitForResponse(path);
  await pending.getByRole("button", { name: "Approve" }).click();
  expect((await refused).status()).toBe(422);
  await expect(label).toHaveAttribute("aria-invalid", "true");
  await expect(label).toBeFocused();
  await expect(pending).toContainText("A client name is 1 to 63 lower-case letters");
  await expect(label).toHaveValue(name);
  expect(await held(fingerprint)).toMatchObject({ status: "pending", label: "proposed" });

  await label.fill(name);
  await pending.getByRole("button", { name: "Approve" }).click();
  await expect(keyItem("Approved", fingerprint).getByRole("heading")).toHaveText(name);
  expect(await held(fingerprint)).toMatchObject({ status: "approved", label: name });
});

test("an operator rejects a key, which can enroll again", async () => {
  const key = newKey();
  const fingerprint = fingerprintOf(key);
  await enroll(page.request, origin, key, "stranger");
  await open();
  const pending = keyItem("Pending", fingerprint);
  await pending.getByRole("button", { name: "Reject" }).click();
  await expect(dialog()).toContainText("Whoever holds it can enroll it again.");
  await expect(dialog()).toContainText(fingerprint);
  await dialog().getByRole("button", { name: "Reject key" }).click();
  await expect(page.getByText("Rejected the key. It can enroll again.")).toBeVisible();
  await expect(pending).toHaveCount(0);
  expect(await held(fingerprint)).toBeUndefined();
  expect((await enroll(page.request, origin, key)).status()).toBe(201);
});

test("a decision that another operator made first is said, and the list follows", async () => {
  const [approvedFirst, rejectedFirst] = [await waiting("first"), await waiting("second")];
  await open();
  const [one, two] = [keyItem("Pending", approvedFirst.fingerprint), keyItem("Pending", rejectedFirst.fingerprint)];
  await expect(one).toBeVisible();
  await expect(two).toBeVisible();
  await call(page, "POST", `/api/client-keys/${approvedFirst.id}/approve`, { label: "by-another" });
  await call(page, "POST", `/api/client-keys/${rejectedFirst.id}/reject`);
  await one.getByRole("button", { name: "Approve" }).click();
  await expect(page.getByText("The key was not approved. This key is approved already")).toBeVisible();
  await expect(keyItem("Approved", approvedFirst.fingerprint).getByRole("heading")).toHaveText("by-another");
  await expect(two).toHaveCount(0);
});

test("a list that could not be loaded does not look empty", async () => {
  await page.route("**/api/client-*", (route) => route.fulfill({ status: 400, json: { code: "x", message: "No." } }));
  await open();
  await expect(page.getByText("The CAs could not be loaded")).toBeVisible();
  await expect(page.getByText("The keys could not be loaded")).toBeVisible();
  await expect(page.getByText("No CA is trusted.")).toHaveCount(0);
  await checkView(page, "clients-failed");
  await page.unrouteAll();
  await page.getByRole("button", { name: "Try again" }).first().click();
  await expect(page.getByText("No CA is trusted.")).toBeVisible();
});

test("the navigation keeps to two rows on a phone while a request waits", async () => {
  const submitted = await submitRequest(page.request, origin, { label: "Waits", subject: { kind: "other", id: "x" } });
  expect(submitted.status()).toBe(201);
  await page.reload();
  const items = page.getByRole("navigation", { name: "Main" }).getByRole("listitem");
  await expect(items.getByLabel(/waiting for you/)).toBeVisible();
  await page.setViewportSize({ width: 390, height: 664 });
  const tops = await items.evaluateAll((all) => all.map((item) => (item as HTMLElement).offsetTop));
  expect(new Set(tops).size).toBe(2);
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  await call(page, "POST", `/api/requests/${(await submitted.json()).id}/deny`);
});
