import { describe, expect, it } from "vitest";
import type { Terms, TokenEntry } from "@/lib/api";
import {
  differences,
  emptyTemplateForm,
  formFromTerms,
  formFromToken,
  formFromTokenForm,
  limitsText,
  type TemplateForm,
  templateErrorKey,
  templateErrors,
  templateName,
  toTerms,
} from "@/lib/template-form";
import { emptyForm, type Row, rowField } from "@/lib/token-form";

const release: Terms = {
  label: "Release",
  "operator-choice": { delegable: true },
  grants: [
    { name: "merge", value: "wyrd-company/kynes", delegable: true },
    { name: "release", value: null, delegable: false },
  ],
  directives: ["Wait for CI"],
  "lifetime-seconds": 5400,
  limits: { "valid-for-seconds": 86_400, "max-tokens": 5 },
};
const team = { scope: "team" as const, name: "release" };

function valid(change: Partial<TemplateForm>): TemplateForm {
  return { ...emptyTemplateForm(), name: "release", label: "Release", ...change };
}

describe("toTerms", () => {
  it("gives back what a template holds, so an earlier revision is restored as it was", () => {
    for (const terms of [
      release,
      { ...release, "operator-choice": null, grants: [], directives: [], "lifetime-seconds": null, limits: null },
      { ...release, limits: { "valid-for-seconds": null, "max-tokens": 1 } },
      { ...release, limits: { "valid-for-seconds": 90, "max-tokens": null } },
    ])
      expect(toTerms(formFromTerms(terms, team))).toEqual(terms);
  });

  it("leaves a grant without a value blank, and a row without either half out", () => {
    const grant = (name: string, value: string): Row => ({ key: name, type: "grant", name, value, delegable: false });
    const terms = toTerms(valid({ rows: [grant("merge", ""), grant("", ""), grant("release", "x")] }));
    expect(terms.grants).toEqual([
      { name: "merge", value: null, delegable: false },
      { name: "release", value: "x", delegable: false },
    ]);
  });
});

describe("saving a token as a template", () => {
  const token = {
    label: "Kynes release night",
    subject: { kind: "other", id: "x" },
    "operator-choice": null,
    grants: [{ name: "merge", value: "a", delegable: true }],
    directives: [],
    "expires-at": "2026-12-17T08:00:00Z",
    "lifetime-seconds": 28_800,
  } as unknown as TokenEntry;

  it("copies a lifetime, does not convert a date, and keeps no expiry as that", () => {
    expect(formFromToken(token).lifetime).toBe(28_800);
    expect(formFromToken({ ...token, "lifetime-seconds": null }).lifetime).toBeNull();
    expect(formFromToken({ ...token, "lifetime-seconds": null, "expires-at": null }).lifetime).toBe("none");
    expect(formFromTokenForm({ ...emptyForm(), ttl: 28_800 }).lifetime).toBe(28_800);
    expect(formFromTokenForm({ ...emptyForm(), ttl: "date", date: "2031-01-01T00:00" }).lifetime).toBeNull();
    expect(formFromTokenForm({ ...emptyForm(), ttl: "none" }).lifetime).toBe("none");
  });

  it("asks how long each token lasts before it is saved", () => {
    const form = { ...formFromToken({ ...token, "lifetime-seconds": null }), name: "x" };
    expect(templateErrors(form)).toEqual({ lifetime: "Choose how long each token lasts, or no expiry." });
  });

  it("is personal and has no name until the operator chooses", () => {
    const { scope, name, validFor, maxTokens } = formFromToken(token);
    expect([scope, name, validFor, maxTokens]).toEqual(["personal", "", "none", ""]);
  });
});

describe("templateErrors", () => {
  it("finds nothing wrong with a blank value", () => {
    expect(templateErrors(formFromTerms(release, team))).toEqual({});
  });

  it("checks the name, the label and the number of tokens", () => {
    expect(Object.keys(templateErrors(emptyTemplateForm())).sort()).toEqual(["label", "name"]);
    for (const name of ["Release", "-x", "a b", "alice/x"]) expect(templateErrors(valid({ name })).name).toBeDefined();
    for (const maxTokens of ["0", "-1", "1.5", "1e3", "five", "9007199254740993"])
      expect(templateErrors(valid({ maxTokens })).maxTokens, maxTokens).toBeDefined();
    for (const maxTokens of ["", " ", "1", "5"]) expect(templateErrors(valid({ maxTokens }))).toEqual({});
  });
});

describe("templateErrorKey", () => {
  it("finds where each field of the service shows", () => {
    const form = formFromTerms(release, team);
    const keys = ["name", "label", "lifetime-seconds", "limits", "limits.max-tokens", "limits.valid-for-seconds"].map(
      (field) => templateErrorKey(field, form),
    );
    expect(keys).toEqual(["name", "label", "lifetime", "validFor", "maxTokens", "validFor"]);
    expect(templateErrorKey("grants[1]", form)).toBe(rowField(form.rows[1].key, "name"));
    expect(templateErrorKey(undefined, form)).toBe("form");
  });
});

describe("differences", () => {
  const changed = (change: Partial<Terms>) => differences(release, { ...release, ...change });

  it("finds none in the same content", () => {
    expect(changed({})).toEqual([]);
  });

  it("names each part that changes, in the form's order", () => {
    const parts = changed({
      limits: null,
      "lifetime-seconds": null,
      directives: [],
      grants: [],
      "operator-choice": null,
      label: "Other",
    });
    expect(parts.map(({ part }) => part)).toEqual([
      "Label",
      "Operator choice",
      "Grants",
      "Directives",
      "Time to live",
      "Voucher limits",
    ]);
    expect(parts[4]).toEqual({ part: "Time to live", before: "1 hour 30 minutes from signing", after: "No expiry" });
  });

  it("tells the operator choice's delegable mark and each limit apart", () => {
    expect(changed({ "operator-choice": { delegable: false } })).toHaveLength(1);
    expect(changed({ limits: { "valid-for-seconds": 86_400, "max-tokens": null } })).toHaveLength(1);
    expect(changed({ limits: { "valid-for-seconds": 86_401, "max-tokens": 5 } })).toHaveLength(1);
  });

  it("shows a grant whose value or mark changed as one removed and one added", () => {
    const [merge, blank] = release.grants;
    const delegable = { ...blank, delegable: true };
    expect(changed({ grants: [merge, delegable] })).toEqual([
      { part: "Grants", grants: { removed: [blank], added: [delegable], reordered: null } },
    ]);
  });

  it("counts blanks of the same name, and says when only the order changed, which decides what fills which", () => {
    const [merge, blank] = release.grants;
    expect(changed({ grants: [merge, blank, blank] })).toEqual([
      { part: "Grants", grants: { removed: [], added: [blank], reordered: null } },
    ]);
    expect(changed({ grants: [blank, merge] })).toEqual([
      { part: "Grants", grants: { removed: [], added: [], reordered: [blank, merge] } },
    ]);
  });
});

it("names a template as it is written everywhere", () => {
  expect(templateName(team, "alice")).toBe("release");
  expect(templateName({ scope: "personal", name: "release" }, "alice")).toBe("alice/release");
});

it("writes voucher limits in words", () => {
  expect(limitsText(release)).toBe("Usable for 24 hours, 5 tokens at most");
  expect(limitsText({ limits: { "valid-for-seconds": null, "max-tokens": 1 } })).toBe("1 token at most");
  expect(limitsText({ limits: null })).toBe("None");
});
