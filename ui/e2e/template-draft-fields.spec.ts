import { expect, type Locator, type Page, test } from "@playwright/test";
import { submitRequest } from "./agent";
import { checkView } from "./check";
import { call, createTemplate, signInAs } from "./session";

type Control = (page: Page) => Locator;
type Field = {
  name: string;
  edit: (page: Page) => Promise<void>;
  retained: (page: Page) => Promise<void>;
};

const reopened = expect.configure({ soft: true, timeout: 1500 });
const textbox =
  (name: string): Control =>
  (page) =>
    page.getByRole("textbox", { name, exact: true });
const grant = (page: Page) => page.getByRole("group", { name: "Grant 1", exact: true });
const operator = (page: Page) => page.getByRole("group", { name: "Operator choice", exact: true });

function text(name: string, control: Control, value: string): Field {
  return {
    name,
    edit: (page) => control(page).fill(value),
    retained: (page) => reopened(control(page), name).toHaveValue(value),
  };
}

function choice(name: string, control: Control): Field {
  return {
    name,
    edit: (page) => control(page).check(),
    retained: (page) => reopened(control(page), name).toBeChecked(),
  };
}

const fields: Field[] = [
  text("name", textbox("Name"), "release-draft"),
  choice("scope", (page) => page.getByRole("radio", { name: "Team", exact: true })),
  text("label", textbox("Label"), "Edited release"),
  choice("operator choice", (page) => operator(page).getByRole("checkbox", { name: "Include the operator choice" })),
  {
    ...choice("operator choice delegable", (page) => operator(page).getByRole("checkbox", { name: "Delegable" })),
    edit: async (page) => {
      await operator(page).getByRole("checkbox", { name: "Include the operator choice" }).check();
      await operator(page).getByRole("checkbox", { name: "Delegable" }).check();
    },
  },
  text("grant name", (page) => grant(page).getByLabel("Name", { exact: true }), "deploy"),
  text("grant value", (page) => grant(page).getByLabel("Value", { exact: true }), "example/staging"),
  text("grant value emptied", (page) => grant(page).getByLabel("Value", { exact: true }), ""),
  choice("grant delegable", (page) => grant(page).getByRole("checkbox", { name: "Delegable" })),
  text("directive", textbox("Text"), "Deploy after the operator verifies the change."),
  {
    name: "row added",
    edit: async (page) => {
      await textbox("Name")(page).fill("release-draft");
      await page.getByRole("button", { name: "Add grant", exact: true }).click();
    },
    retained: (page) => reopened(page.getByRole("group", { name: "Grant 2", exact: true }), "row added").toBeVisible(),
  },
  {
    name: "row removed",
    edit: (page) => page.getByRole("button", { name: "Remove grant 1", exact: true }).click(),
    retained: (page) => reopened(grant(page), "row removed").toHaveCount(0),
  },
  choice("lifetime", (page) =>
    page
      .getByRole("group", { name: "Time to live", exact: true })
      .getByRole("radio", { name: "24 hours", exact: true }),
  ),
  choice("time limit", (page) =>
    page
      .getByRole("group", { name: "The voucher can be used for", exact: true })
      .getByRole("radio", { name: "24 hours", exact: true }),
  ),
  text("count", textbox("Most tokens it yields"), "7"),
];

const terms = {
  label: "Release terms",
  grants: [{ name: "merge", value: "example/release", delegable: false }],
  directives: ["Check CI before merging."],
  "lifetime-seconds": 3600,
};
const subject = { kind: "other", id: "release-thread" };

for (const source of ["token-request", "new-token", "token-row", "voucher-page"] as const) {
  test(`template draft fields survive reopening from the ${source}`, async ({ page, baseURL }) => {
    test.setTimeout(90_000);
    await signInAs(page, `template-fields-${source}`);
    const linked = source === "token-row" || source === "voucher-page";
    if (linked) await call(page, "POST", "/api/key");
    const saveAsTemplate = page.getByRole(linked ? "link" : "button", { name: "Save as template", exact: true });
    let start: string;
    switch (source) {
      case "token-request": {
        const response = await submitRequest(page.request, baseURL ?? "", { ...terms, subject });
        expect(response.status()).toBe(201);
        const { id } = await response.json();
        start = `/requests/${id}`;
        break;
      }
      case "new-token": {
        const id = await createTemplate(
          page,
          "release-field-source",
          { ...terms, "operator-choice": null },
          "personal",
        );
        start = `/tokens/new?template=${id}`;
        break;
      }
      case "token-row":
        await call(page, "POST", "/api/tokens", { ...terms, subject });
        start = "/tokens";
        break;
      case "voucher-page": {
        const { voucher } = await call(page, "POST", "/api/vouchers", { ...terms, limits: { "max-tokens": 2 } });
        start = `/vouchers/${voucher.id}`;
        break;
      }
    }

    for (const field of fields) {
      await test.step(field.name, async () => {
        await page.goto(start);
        await saveAsTemplate.click();
        await expect(textbox("Name")(page)).toHaveValue("");
        await field.edit(page);
        if (source === "token-row") await page.goBack();
        else if (source === "voucher-page") await page.getByRole("link", { name: "Back to voucher" }).click();
        else {
          const label = source === "token-request" ? "Back to the request" : "Back to the token";
          await page.getByRole("button", { name: label, exact: true }).click();
        }
        await saveAsTemplate.click();
        await expect(page.getByRole("heading", { name: linked ? "New template" : "Save as template" })).toBeVisible();
        await expect(textbox("Name")(page)).toBeVisible();
        await field.retained(page);
        if (field.name === "grant value emptied") await checkView(page, `template-fields-${source}`);
      });
    }
  });
}
