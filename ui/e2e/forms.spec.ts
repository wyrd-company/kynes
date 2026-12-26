import { type BrowserContext, expect, type Locator, type Page, test } from "@playwright/test";
import { submitRequest } from "./agent";
import { checkView, marks } from "./check";
import { call, createTemplate, hold, revise, signedIn } from "./session";

// What a form and a comparison owe whoever uses them: a difference that can be seen, a way back that loses nothing, and buttons that stay where
// they are. Each test has its own browsers, and templates of its own.

let origin = "";
let grace: { context: BrowserContext; page: Page };
let heidi: { context: BrowserContext; page: Page };

test.beforeEach(async ({ browser, baseURL }) => {
  origin = baseURL ?? "";
  grace = await signedIn(browser, origin, "grace");
  heidi = await signedIn(browser, origin, "heidi");
  // She has a keypair after the first test.
  await grace.page.request.post("/api/key", { headers: { Origin: origin, "Kynes-Operator": "grace" }, data: {} });
});

test.afterEach(async () => {
  // The other tests run against the same service, and begin with a team that has no templates.
  const { templates } = await call(heidi.page, "GET", "/api/templates");
  for (const { id } of templates) await call(heidi.page, "DELETE", `/api/templates/${id}`);
  await grace.context.close();
  await heidi.context.close();
});

const heading = (page: Page, name: string) => page.getByRole("heading", { level: 1, name, exact: true });
const section = (page: Page, name: string) =>
  page.locator("section").filter({ has: page.getByRole("heading", { name, exact: true }) });
const unique = (name: string) => `${name}-${Math.random().toString(36).slice(2, 8)}`;
const grant = (value: string) => ({ grants: [{ name: "merge", value, delegable: true }] });

// What differs can be seen.

test("a change of nothing but spaces shows wherever two revisions are compared", async () => {
  const { page } = grace;
  const spaced = { ...grant("example/repo "), label: "Kynes  release", directives: ["Ask first\n"] };
  const plain = { ...grant("example/repo"), label: "Kynes release", directives: ["Ask first"] };
  const id = await createTemplate(page, unique("spaces"), spaced);
  await revise(heidi.page, id, 1, plain);
  /** The comparison shows, on the side that has them, what is one space, two spaces and a line feed more. */
  const shows = async (comparison: Locator, sides: { [side in "Before" | "After" | "Removed" | "Added"]: boolean }) => {
    const side = (word: string, text: RegExp) =>
      comparison.getByText(word, { exact: true }).locator("..").filter({ hasText: text });
    for (const [words, found] of [
      [["Before", "After"], [[/Kynes/, "U+0020 ×2"]]],
      [
        ["Removed", "Added"],
        [
          [/merge/, "U+0020"],
          [/Ask first/, "U+000A"],
        ],
      ],
    ] as [("Before" | "After" | "Removed" | "Added")[], [RegExp, string][]][])
      for (const word of words)
        for (const [text, mark] of found) {
          await expect(side(word, text)).toBeVisible();
          if (sides[word]) await expect(marks(side(word, text), mark)).toBeVisible();
          else await expect(side(word, text).locator("[data-mark]")).toHaveCount(0);
        }
  };
  await page.goto(`/templates/${id}`);
  await shows(section(page, "Compare revisions"), { Before: true, After: false, Removed: true, Added: false });
  await checkView(page, "template-compare-spaces");

  // Restoring the one with the spaces, and then saving over someone else's change.
  await page.getByRole("link", { name: "Restore revision 1" }).click();
  const changes = (revision: number) => section(page, `What this changes in revision ${revision}`);
  await shows(changes(2), { Before: false, After: true, Removed: false, Added: true });
  await revise(heidi.page, id, 2, { ...plain, "lifetime-seconds": 60 });
  await page.getByRole("button", { name: "Save as revision 3" }).click();
  await expect(page.getByText("Your changes are not saved")).toBeVisible();
  await shows(changes(3), { Before: false, After: true, Removed: false, Added: true });
});

test("a letter that looks like another shows as what it is when only that changes", async () => {
  const { page } = grace;
  // The first has the Cyrillic letter that looks like a c, an e and an accent apart, and three dots as one character.
  const id = await createTemplate(page, unique("letters"), {
    ...grant("wyrd-\u0441ompany/kynes"),
    label: "Cafe\u0301",
    directives: ["Wait\u2026"],
  });
  await revise(page, id, 1, { ...grant("wyrd-company/kynes"), label: "Caf\u00E9", directives: ["Wait..."] });
  await page.goto(`/templates/${id}`);
  const comparison = section(page, "Compare revisions");
  await expect(comparison).toContainText("Removedmerge = wyrd-\u0441ompany/kynes");
  await expect(comparison).toContainText("Addedmerge = wyrd-company/kynes");
  for (const mark of ["U+0441", "U+0301", "U+00E9", "U+2026"]) await expect(marks(comparison, mark)).toBeVisible();
});

test("a space that cannot be seen shows before a token is signed, and not while one is typing", async () => {
  const { page } = grace;
  await page.goto("/tokens/new");
  await page.getByLabel("Label").fill("Ends in a space ");
  await page.getByLabel("Id").fill("x");
  const first = page.getByRole("group", { name: "Grant 1" });
  await first.getByLabel("Name").fill("merge");
  await first.getByLabel("Value").fill("example/repo ");
  await expect(page.getByText("This holds characters you cannot see")).toHaveCount(0);
  await page.getByRole("button", { name: "Preview" }).click();
  const summary = page.getByRole("region", { name: "Preview" }).locator("dl");
  for (const text of ["Ends in a space", "example/repo"])
    await expect(marks(summary.locator("bdi").filter({ hasText: text }), "U+0020")).toBeVisible();
  // The facts end in a line feed, which is no part of what is signed.
  await expect(marks(page.getByTestId("preview"), "U+000A")).toHaveCount(0);
});

/** Copies what is selected, with the keys or with the command behind the browser's menu, and returns what the clipboard holds then. */
async function copied(page: Page, how: "keys" | "menu"): Promise<string> {
  await page.evaluate(() => navigator.clipboard.writeText("nothing was copied"));
  if (how === "keys") await page.keyboard.press("ControlOrMeta+c");
  else await page.evaluate(() => document.execCommand("copy"));
  return page.evaluate(() => navigator.clipboard.readText());
}

test("copying a text that carries marks gives what it holds, wherever it is shown", async () => {
  const { page } = grace;
  const held = {
    label: "Two  spaces,\u00A0one that stays,\u202E a turn and an end ",
    ...grant("example/repo  "),
    directives: ["Ask first \n\ttwice\n"],
  };
  /** Copies the whole of a part of the page, and finds the texts in it as they are, without a mark. */
  const gives = async (part: Locator, texts: string[]) => {
    await expect(marks(part, "U+0020 ×2").first()).toBeVisible();
    for (const how of ["keys", "menu"] as const) {
      await part.selectText();
      const text = await copied(page, how);
      for (const one of texts) expect(text, how).toContain(one);
      expect(text, how).not.toMatch(/U\+[0-9A-F]{4}|space, /);
    }
  };
  const texts = [held.label, "example/repo  ", "Ask first \n\ttwice"];

  // The preview, of a token here and of a request below.
  const id = await createTemplate(page, unique("copied"), held);
  await page.goto(`/tokens/new?template=${id}`);
  await page.getByLabel("Id").fill("x");
  await page.getByRole("button", { name: "Preview" }).click();
  const preview = page.getByTestId("preview");
  const facts = [`label("${held.label}");`, 'grant("merge", "example/repo  ");'];
  await gives(preview, facts);
  await gives(page.getByRole("region", { name: "Preview" }).locator("dl"), texts);

  // A part of it: from within a word to within another with the mouse, and from there to the end of the line with the keys.
  const start = (text: string) =>
    preview.evaluate((pre, text) => {
      const walker = document.createTreeWalker(pre, NodeFilter.SHOW_TEXT);
      for (let node = walker.nextNode(); node; node = walker.nextNode()) {
        const at = node.textContent?.indexOf(text) ?? -1;
        if (at < 0) continue;
        const range = document.createRange();
        range.setStart(node, at);
        range.setEnd(node, at + 1);
        const { left, top, height } = range.getBoundingClientRect();
        return { x: left + 1, y: top + height / 2 };
      }
      throw new Error(`"${text}" is not in the preview`);
    }, text);
  await preview.scrollIntoViewIfNeeded();
  const [from, to] = [await start("wo"), await start("ces,")];
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  await page.mouse.move(to.x, to.y, { steps: 5 });
  await page.mouse.up();
  expect(await copied(page, "keys")).toBe("wo  spa");
  await page.keyboard.press("Shift+End");
  expect(await copied(page, "menu")).toBe(`${held.label.slice(1)}");`);

  // The token list, where a mark is also heard for what it is, and the character that it stands for is not.
  await call(page, "POST", "/api/tokens", { ...held, subject: { kind: "other", id: "x" } });
  await page.goto("/tokens");
  const inList = (list: Page) =>
    list
      .getByRole("listitem")
      .filter({ has: list.getByRole("heading", { name: /^Two/ }) })
      .first();
  await gives(inList(page), texts);
  await expect(inList(page).getByRole("heading")).toHaveAccessibleName(
    "TwoU+0020 ×2 (space, 2 times) spaces,U+00A0 (no-break space) one that stays,U+202E (right-to-left override) a turn and an endU+0020 (space)",
  );

  const request = await submitRequest(page.request, origin, { ...held, subject: { kind: "other", id: "x" } });
  await page.goto("/requests");
  await gives(inList(page), texts);
  await page.goto(`/requests/${(await request.json()).id}`);
  await page.getByRole("button", { name: "Preview" }).click();
  await gives(preview, facts);
  await call(page, "POST", `/api/requests/${(await request.json()).id}/deny`);

  // A comparison, which also marks letters that can be seen.
  await revise(page, id, 1, {
    label: "Two spaces, one that stays, a turn and an end",
    ...grant("ex\u0430mple/repo"),
    directives: ["Ask first\ntwice"],
  });
  await page.goto(`/templates/${id}`);
  await gives(section(page, "Compare revisions").locator("dl"), [
    ...texts,
    "Two spaces, one that stays, a turn and an end",
    "ex\u0430mple/repo",
    "Ask first\ntwice",
  ]);
});

test("one text that begins or ends in what cannot be seen is copied without its marks, however it is selected", async () => {
  const { page } = grace;
  const held = {
    label: "\u200B\u202EBegins and ends unseen  ",
    ...grant("  example/repo  "),
    directives: ["Ends in a line feed\n"],
  };
  const id = await createTemplate(page, unique("alone"), held);
  await page.goto(`/tokens/new?template=${id}`);
  await page.getByLabel("Id").fill("x");
  await page.getByRole("button", { name: "Preview" }).click();
  const summary = page.getByRole("region", { name: "Preview" }).locator("dl");
  /** The one text, and nothing beside it whose space could stand for what is missing. */
  const alone = (text: string) => summary.locator("bdi").filter({ hasText: text });

  /** What is copied, but for line breaks at its end, which are the browser's to decide. */
  const characters = async (how: "keys" | "menu") => (await copied(page, how)).replace(/\n+$/, "");
  for (const [field, text] of [
    [alone("Begins"), held.label],
    [alone("example/repo"), "  example/repo  "],
    [alone("Ends in"), "Ends in a line feed"],
  ] as const)
    for (const how of ["keys", "menu"] as const) {
      await field.selectText();
      expect(await characters(how), how).toBe(text);
    }

  // With the mouse: across the whole text, and from on the mark that it begins with.
  const drag = async (field: Locator, from: number) => {
    const box = await field.boundingBox();
    if (!box) throw new Error("the text is not on the page");
    const y = box.y + box.height / 2;
    // A drag that selects nothing would leave what was selected before.
    await page.evaluate(() => getSelection()?.removeAllRanges());
    await page.mouse.move(box.x + from, y);
    await page.mouse.down();
    await page.mouse.move(box.x + box.width / 2, y);
    await page.mouse.move(box.x + box.width + 8, y);
    await page.mouse.up();
  };
  await alone("Begins").scrollIntoViewIfNeeded();
  for (const from of [-3, 10]) {
    await drag(alone("Begins"), from);
    expect(await characters("keys"), `from ${from} px`).toBe(held.label);
  }
  await alone("Begins").getByText("Begins and ends unseen", { exact: true }).click({ clickCount: 3 });
  expect(await characters("keys")).toBe(held.label);
});

test("a comparison is written in text that can be read", async () => {
  const { page } = grace;
  const id = await createTemplate(page, unique("captions"));
  await revise(page, id, 1, {
    label: "Other",
    directives: [],
    "lifetime-seconds": 60,
    limits: { "max-tokens": 1 },
    ...grant("x "),
  });
  await page.goto(`/templates/${id}`);
  await expect(marks(section(page, "Compare revisions"), "U+0020")).toBeVisible();
  const small = await section(page, "Compare revisions")
    .locator("dl")
    .evaluate((list) =>
      [...list.querySelectorAll("*")]
        .filter(
          (element) =>
            element.matches("[data-label]") ||
            [...element.childNodes].some((node) => node.nodeType === Node.TEXT_NODE && node.textContent?.trim()),
        )
        .filter((element) => Number.parseFloat(getComputedStyle(element).fontSize) < 14)
        .map((element) => `${element.outerHTML} ${getComputedStyle(element).fontSize}`),
    );
  expect(small).toEqual([]);
});

// A way back loses nothing.

const pick = async (page: Page, name: string) => {
  await page.getByRole("combobox", { name: "Start from a template" }).click();
  await page.getByRole("option", { name, exact: true }).click();
  await expect(page.getByText(`Filled in from ${name}, revision 1.`)).toBeVisible();
};

test("coming back from saving a template leaves the token as it was, with its preview and what Undo restores", async () => {
  const { page } = grace;
  const [one, two] = [unique("one"), unique("two")];
  await createTemplate(page, one, { ...grant("a"), label: "From one" });
  await createTemplate(page, two, { ...grant("b"), label: "From two" });
  await page.goto("/tokens/new");
  await page.getByLabel("Label").fill("My own draft");
  await page.getByLabel("Id").fill("my-thread");
  await pick(page, one);
  await pick(page, two);
  await page.getByRole("button", { name: "Preview" }).click();
  await expect(page.getByTestId("preview")).toContainText('label("From two")');

  const label = page.getByLabel("Label");
  const template = async () => {
    await page.getByRole("button", { name: "Save as template" }).click();
    await expect(heading(page, "Save as template")).toBeVisible();
  };
  await template();
  await page.getByLabel("Name").first().fill("not-saved-yet");
  await label.fill("Changed for the template");
  await page.getByRole("button", { name: "Back to the token" }).click();
  await expect(heading(page, "New token")).toBeFocused();
  await expect(page.getByText(`Filled in from ${two}, revision 1.`)).toBeVisible();
  await expect(page.getByTestId("preview")).toContainText('label("From two")');
  await expect(page.getByRole("button", { name: "Sign token" })).toBeEnabled();

  // What was written for the template is there again too, for as long as it is made from the same token.
  await template();
  await expect(page.getByLabel("Name").first()).toHaveValue("not-saved-yet");
  await expect(label).toHaveValue("Changed for the template");
  await page.getByLabel("Name").first().fill(unique("saved"));
  await page.getByRole("button", { name: "Save template" }).click();
  await expect(heading(page, "New token")).toBeVisible();

  // Undo goes back a step at a time, to what was written before any template.
  const undo = page.getByRole("button", { name: "Undo" });
  await undo.click();
  await expect(label).toHaveValue("From one");
  await undo.click();
  await expect(label).toHaveValue("My own draft");
  await expect(page.getByLabel("Id")).toHaveValue("my-thread");
  await expect(undo).toHaveCount(0);
  await label.fill("Another token");
  await template();
  await expect(page.getByLabel("Name").first()).toHaveValue("");
  await expect(label).toHaveValue("Another token");
});

test("coming back from saving a template leaves the request as it was reviewed", async () => {
  const { page } = grace;
  const submitted = await submitRequest(page.request, origin, { label: "Asked", subject: { kind: "other", id: "x" } });
  const { id } = await submitted.json();
  await page.goto(`/requests/${id}`);
  await page.getByLabel("Label").fill("Reviewed");
  await page.getByRole("button", { name: "Preview" }).click();
  await expect(page.getByTestId("preview")).toContainText('label("Reviewed")');
  await page.getByRole("button", { name: "Save as template" }).click();
  await page.getByLabel("Name").first().fill("kept-for-the-request");
  await page.getByRole("button", { name: "Back to the request" }).click();
  await expect(page.getByLabel("Label")).toHaveValue("Reviewed");
  await expect(page.getByTestId("preview")).toContainText('label("Reviewed")');
  await page.getByRole("button", { name: "Save as template" }).click();
  await expect(page.getByLabel("Name").first()).toHaveValue("kept-for-the-request");
  await call(page, "POST", `/api/requests/${id}/deny`);
});

test("coming back from saving a template leaves what was said about the token as it was", async () => {
  const { page } = grace;
  const name = unique("gone");
  const id = await createTemplate(page, name);
  await page.goto("/tokens/new");
  await page.getByLabel("Label").fill("My own draft");
  await page.getByLabel("Id").fill("x");
  const thereAndBack = async () => {
    await page.getByRole("button", { name: "Save as template" }).click();
    await expect(heading(page, "Save as template")).toBeVisible();
    await page.getByRole("button", { name: "Back to the token" }).click();
    await expect(heading(page, "New token")).toBeVisible();
  };

  // The template is deleted while it is in the list.
  await page.getByRole("combobox", { name: "Start from a template" }).click();
  await call(heidi.page, "DELETE", `/api/templates/${id}`);
  await page.getByRole("option", { name, exact: true }).click();
  const gone = page.getByText("That template has been deleted. Your form is as it was.");
  await expect(gone).toBeVisible();
  await thereAndBack();
  await expect(gone).toBeVisible();

  // The preview fails, and later the signing.
  const refuse = (url: RegExp, message: string) =>
    page.route(url, (route) =>
      route.request().method() === "POST"
        ? route.fulfill({ status: 503, json: { code: "custody-unavailable", message } })
        : route.continue(),
    );
  await refuse(/\/api\/tokens\/preview$/, "Not now.");
  await page.getByRole("button", { name: "Preview" }).click();
  await expect(page.getByText("The token was not previewed")).toBeVisible();
  await thereAndBack();
  await expect(page.getByText("The token was not previewed")).toBeVisible();
  await page.unroute(/\/api\/tokens\/preview$/);
  await page.getByRole("button", { name: "Preview" }).click();
  await refuse(/\/api\/tokens$/, "Not now.");
  await page.getByRole("button", { name: "Sign token" }).click();
  const reason = page.getByText(/Kynes cannot reach its key store/);
  await expect(page.getByText("The token was not signed")).toBeVisible();
  await expect(reason).toBeVisible();
  await thereAndBack();
  await expect(page.getByText("The token was not signed")).toBeVisible();
  await expect(reason).toBeVisible();
});

// Buttons stay where they are.

const width = async (button: Locator) => (await button.boundingBox())?.width;

/** Presses the button, holds the answer, and compares it with what it was. `busy` is what it says meanwhile. */
async function keepsItsWidth(page: Page, button: Locator, busy: string, url: RegExp, confirm?: string) {
  const before = await width(button);
  const release = await hold(page, url, (method) => method !== "GET");
  await button.click();
  if (confirm) await page.getByRole("alertdialog").getByRole("button", { name: confirm }).click();
  const meanwhile = page.getByRole("button", { name: busy });
  await expect(meanwhile).toBeVisible();
  expect(await width(meanwhile), busy).toBe(before);
  await release();
}

test("a button keeps its width while it says what it is doing", async () => {
  const { page } = grace;
  const button = (name: string) => page.getByRole("button", { name, exact: true });
  await page.goto("/tokens/new");
  await page.getByLabel("Label").fill(unique("Widths"));
  await page.getByLabel("Id").fill("x");
  await keepsItsWidth(page, button("Preview"), "Previewing…", /\/preview$/);
  await keepsItsWidth(page, button("Sign token"), "Signing…", /\/api\/tokens$/);
  await expect(heading(page, "Token signed")).toBeVisible();
  const copy = button("Copy token");
  const before = await width(copy);
  await copy.click();
  expect(await width(button("Copied"))).toBe(before);
  await page.getByRole("link", { name: "See your tokens" }).click();
  const row = page
    .getByRole("listitem")
    .filter({ has: page.getByRole("heading", { name: /^Widths/ }) })
    .first();
  await keepsItsWidth(page, row.getByRole("button", { name: "Revoke" }), "Revoking…", /\/revoke$/, "Revoke token");

  const id = await createTemplate(page, unique("widths"));
  await page.goto(`/templates/${id}/edit`);
  await page.getByLabel("Label").fill("Saved");
  await keepsItsWidth(page, button("Save as revision 2"), "Saving…", /\/revisions$/);
  await expect(page.getByRole("heading", { name: "Revision 2" })).toBeVisible();
  const show = page.getByRole("button", { name: "Show what revision 1 holds" });
  const shown = await width(show);
  await show.click();
  expect(await width(page.getByRole("button", { name: "Hide what revision 1 holds" }))).toBe(shown);
  await keepsItsWidth(page, button("Delete"), "Deleting…", /\/api\/templates\/[0-9a-f]+$/, "Delete template");
  await expect(page).toHaveURL(/\/templates$/);

  const ask = async () =>
    (await (await submitRequest(page.request, origin, { label: "Asked", subject: { kind: "other", id: "x" } })).json())
      .id;
  await page.goto(`/requests/${await ask()}`);
  await keepsItsWidth(page, button("Deny request"), "Denying…", /\/deny$/, "Deny request");
  await expect(page.getByText("No token was signed for this request.")).toBeVisible();
  await page.goto(`/requests/${await ask()}`);
  await button("Preview").click();
  await keepsItsWidth(page, button("Approve and sign token"), "Signing…", /\/approve$/);
  await expect(heading(page, "Token signed")).toBeVisible();
});

test("what cannot be undone stands apart from the everyday actions", async () => {
  const { page } = grace;
  await call(page, "POST", "/api/tokens", {
    label: unique("Apart"),
    subject: { kind: "other", id: "x" },
    ...grant("wyrd-company/kynes"),
  });
  const { id } = await (
    await submitRequest(page.request, origin, { label: "Asked", subject: { kind: "other", id: "x" } })
  ).json();
  const template = await createTemplate(page, unique("apart"));
  /** How far apart two controls are, side by side or one under the other. */
  const between = async (a: Locator, b: Locator) => {
    const [from, to] = [await a.boundingBox(), await b.boundingBox()];
    if (!from || !to) throw new Error("a control is not on the page");
    const across = Math.max(to.x - (from.x + from.width), from.x - (to.x + to.width));
    const down = Math.max(to.y - (from.y + from.height), from.y - (to.y + to.height));
    return Math.max(across, down);
  };
  for (const size of [
    { width: 1280, height: 800 },
    { width: 390, height: 844 },
    { width: 320, height: 640 },
  ]) {
    await page.setViewportSize(size);
    const fits = async () =>
      expect(await page.evaluate(() => document.documentElement.scrollWidth), `${size.width}`).toBeLessThanOrEqual(
        size.width,
      );
    await page.goto("/tokens");
    const row = page
      .getByRole("listitem")
      .filter({ has: page.getByRole("heading", { name: /^Apart/ }) })
      .first();
    const [copy, save, revoke] = [
      row.getByRole("button", { name: "Copy token" }),
      row.getByRole("link", { name: "Save as template" }),
      row.getByRole("button", { name: "Revoke" }),
    ];
    const everyday = await between(copy, save);
    expect(everyday, `${size.width}`).toBeLessThanOrEqual(8);
    for (const other of [copy, save])
      expect(await between(other, revoke), `${size.width}`).toBeGreaterThanOrEqual(2 * everyday);
    // The grants keep their room: a value of a usual length is not broken.
    const value = await row.getByText("wyrd-company/kynes").boundingBox();
    expect(value?.height ?? Infinity, `${size.width}`).toBeLessThan(26);

    await fits();

    await page.goto(`/templates/${template}`);
    const remove = page.getByRole("button", { name: "Delete" });
    for (const name of ["Edit", "New token"])
      expect(
        await between(page.getByRole("main").getByRole("link", { name }), remove),
        `${name} ${size.width}`,
      ).toBeGreaterThanOrEqual(16);
    await fits();

    await page.goto(`/requests/${id}`);
    const deny = page.getByRole("button", { name: "Deny request" });
    for (const name of ["Preview", "Save as template"])
      expect(await between(page.getByRole("button", { name }), deny), `${name} ${size.width}`).toBeGreaterThanOrEqual(
        16,
      );
    await fits();
  }
  await call(page, "POST", `/api/requests/${id}/deny`);
});

test("keyboard preview focuses the mounted heading under sixfold CPU slowdown", async ({ page, context }) => {
  const cdp = await context.newCDPSession(page);
  await cdp.send("Emulation.setCPUThrottlingRate", { rate: 6 });
  try {
    await page.goto("/dev/sign-in?operator=slow-preview");
    await page.goto("/tokens/new");
    await page.getByLabel("Id", { exact: true }).fill("slow-preview-thread");
    const label = page.getByLabel("Label", { exact: true });
    const preview = page.getByRole("button", { name: "Preview", exact: true });
    const heading = page.getByRole("heading", { name: "Preview", exact: true });
    for (let attempt = 1; attempt <= 12; attempt++) {
      await label.fill(`Keyboard preview ${attempt}`);
      await expect(heading).toHaveCount(0);
      await preview.press("Enter");
      await expect(heading, `Keyboard preview ${attempt}`).toBeFocused();
      await expect(heading).toHaveCSS("outline-style", "solid");
    }
  } finally {
    await cdp.send("Emulation.setCPUThrottlingRate", { rate: 1 });
    await cdp.detach();
  }
});
