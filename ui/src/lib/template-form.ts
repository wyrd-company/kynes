// The template form's state, how it becomes a template's terms, and how two revisions differ. Kept apart from the views so it can be tested without a browser.

import type { Template, TemplateScope, Terms, TokenEntry, VoucherEntry } from "@/lib/api";
import { DEFAULT_DURATION, formatDuration } from "@/lib/time";
import {
  type ErrorKey,
  type Errors,
  emptyGrant,
  errorKeyFor,
  filledRows,
  labelError,
  otherDuration,
  rowField,
  type TermsForm,
  type TokenForm,
  termsForm,
} from "@/lib/token-form";

export interface TemplateForm extends TermsForm {
  scope: TemplateScope;
  name: string;
  /** Seconds from each token's signing, or null while that is still to be chosen. */
  lifetime: number | "none" | null;
  /** A lifetime or a time limit that the form started with and that is not among those always offered. It stays on offer. */
  otherLifetime?: number;
  /** Seconds from the voucher's creation. */
  validFor: number | "none" | null;
  otherValidFor?: number;
  /** As it is typed. Empty for no limit. */
  maxTokens: string;
}

const UNNAMED = { scope: "personal" as const, name: "", validFor: "none" as const, maxTokens: "" };

export function emptyTemplateForm(): TemplateForm {
  return {
    ...UNNAMED,
    label: "",
    choice: false,
    choiceDelegable: false,
    rows: [emptyGrant()],
    lifetime: DEFAULT_DURATION,
  };
}

/** The form for a revision that starts with the content of `terms`. */
export function formFromTerms(terms: Terms, { scope, name }: Pick<Template, "scope" | "name">): TemplateForm {
  const [lifetime, validFor] = [terms["lifetime-seconds"], terms.limits?.["valid-for-seconds"] ?? null];
  return {
    ...termsForm(terms),
    scope,
    name,
    lifetime: lifetime ?? "none",
    otherLifetime: otherDuration(lifetime),
    validFor: validFor ?? "none",
    otherValidFor: otherDuration(validFor),
    maxTokens: terms.limits?.["max-tokens"]?.toString() ?? "",
  };
}

/** What a token form holds, to save as a template. A date is not converted, so how long each token lasts is still to be chosen. */
export function formFromTokenForm(form: TokenForm): TemplateForm {
  const { label, choice, choiceDelegable, rows, ttl } = form;
  return {
    ...UNNAMED,
    label,
    choice,
    choiceDelegable,
    rows: rows.map(({ source: _source, ...row }) => row),
    lifetime: ttl === "date" ? null : ttl,
    otherLifetime: form.otherDuration,
  };
}

/** What a token holds, to save as a template. As with a form, an expiry that was given as a date is not converted. */
export function formFromToken(token: TokenEntry): TemplateForm {
  const lifetime = token["lifetime-seconds"];
  return {
    ...UNNAMED,
    ...termsForm(token),
    lifetime: lifetime ?? (token["expires-at"] ? null : "none"),
    otherLifetime: otherDuration(lifetime),
  };
}

/** A fixed voucher expiry has to be chosen again before it becomes a template. */
export function formFromVoucher(voucher: VoucherEntry): TemplateForm {
  const form = formFromTerms(voucher, UNNAMED);
  return {
    ...form,
    validFor: voucher.limits["expires-at"] && form.validFor === "none" ? null : form.validFor,
  };
}

/** The terms the form describes. A grant with a name and no value is blank. */
export function toTerms(form: TemplateForm): Terms {
  const { grants, directives } = filledRows(form);
  const validFor = form.validFor === "none" ? null : form.validFor;
  const maxTokens = form.maxTokens.trim() ? Number(form.maxTokens) : null;
  return {
    label: form.label,
    "operator-choice": form.choice ? { delegable: form.choiceDelegable } : null,
    grants: grants.map((row) => ({ name: row.name.trim(), value: row.value || null, delegable: row.delegable })),
    directives: directives.map((row) => row.text),
    "lifetime-seconds": typeof form.lifetime === "number" ? form.lifetime : null,
    limits: validFor === null && maxTokens === null ? null : { "valid-for-seconds": validFor, "max-tokens": maxTokens },
  };
}

const NAME = /^[a-z0-9][a-z0-9-]*$/;

/** The checks the interface makes before it asks the service. The service checks everything again. */
export function templateErrors(form: TemplateForm): Errors {
  const errors: Errors = {};
  if (!form.name) errors.name = "Give the template a name.";
  else if (!NAME.test(form.name))
    errors.name = "A template name uses lower-case letters, digits and hyphens, and starts with a letter or a digit.";
  const label = labelError(form.label, "Give a label. Each token made from the template has it, unless it is changed.");
  if (label) errors.label = label;
  for (const row of filledRows(form).grants)
    if (!row.name.trim()) errors[rowField(row.key, "name")] = "Choose or type a grant name.";
  if (form.lifetime === null) errors.lifetime = "Choose how long each token lasts, or no expiry.";
  if (form.validFor === null) errors.validFor = "Choose a duration for the voucher or no time limit.";
  const tokens = form.maxTokens.trim();
  if (tokens && !(/^\d+$/.test(tokens) && Number(tokens) >= 1 && Number.isSafeInteger(Number(tokens))))
    errors.maxTokens = "Give a whole number of tokens, at least 1, or leave it empty for no limit.";
  return errors;
}

/** Where the service's `field` for a template shows in the form. */
export function templateErrorKey(field: string | undefined, form: TemplateForm): ErrorKey {
  if (field === "name" || field === "scope") return field;
  if (field?.startsWith("lifetime-seconds")) return "lifetime";
  if (field === "limits.max-tokens") return "maxTokens";
  if (field?.startsWith("limits")) return "validFor";
  return errorKeyFor(field, form);
}

/** The template's name as it is written everywhere: `<name>` for the team's, and `<operator>/<name>` for a personal one, which only `operator`, its owner, sees. */
export function templateName({ scope, name }: Pick<Template, "scope" | "name">, operator: string): string {
  return scope === "team" ? name : `${operator}/${name}`;
}

/** What differs between two contents: a value before and after, or what a list lost and gained. */
export type Difference =
  | { part: string; before: string; after: string }
  | { part: string; grants: ListChange<Terms["grants"][number]> }
  | { part: string; directives: ListChange<string> };

export interface ListChange<Item> {
  removed: Item[];
  added: Item[];
  /** The whole list as it is afterwards, when what both have is in another order. */
  reordered: Item[] | null;
  /** The previous order of the same rows when comparing a change that would be undone. */
  previousOrder?: Item[];
}

/** `text` writes an item so that two are the same item when their texts are equal. */
function listChange<Item>(before: Item[], after: Item[], text: (item: Item) => string): ListChange<Item> | null {
  const [was, is] = [before.map(text), after.map(text)];
  /** For each item, whether the other list has it too, each of the other's counted once. */
  const shared = (items: string[], others: string[]) => {
    const left = [...others];
    return items.map((item) => {
      const at = left.indexOf(item);
      if (at >= 0) left.splice(at, 1);
      return at >= 0;
    });
  };
  const [kept, stayed] = [shared(was, is), shared(is, was)];
  const removed = before.filter((_, index) => !kept[index]);
  const added = after.filter((_, index) => !stayed[index]);
  const [wasShared, isShared] = [was.filter((_, index) => kept[index]), is.filter((_, index) => stayed[index])];
  const inOrder = wasShared.every((item, index) => item === isShared[index]);
  if (removed.length === 0 && added.length === 0 && inOrder) return null;
  return { removed, added, reordered: inOrder ? null : after };
}

/** How `after` differs from `before`, part by part, in the order the form has them. */
export function differences(before: Terms, after: Terms): Difference[] {
  const found: Difference[] = [];
  const value = (part: string, show: (terms: Terms) => string) => {
    const [was, is] = [show(before), show(after)];
    if (was !== is) found.push({ part, before: was, after: is });
  };
  value("Label", (terms) => terms.label);
  value("Operator choice", ({ "operator-choice": choice }) => {
    if (!choice) return "Not included";
    return choice.delegable ? "Included, delegable" : "Included, not delegable";
  });
  const grants = listChange(before.grants, after.grants, (grant) =>
    JSON.stringify([grant.name, grant.value, grant.delegable]),
  );
  if (grants) found.push({ part: "Grants", grants });
  const directives = listChange(before.directives, after.directives, (text) => text);
  if (directives) found.push({ part: "Directives", directives });
  value("Time to live", (terms) => lifetimeText(terms));
  value("Voucher limits", (terms) => limitsText(terms));
  return found;
}

export function lifetimeText({ "lifetime-seconds": lifetime }: Pick<Terms, "lifetime-seconds">): string {
  return lifetime === null ? "No expiry" : `${formatDuration(lifetime)} from signing`;
}

export function limitsText({ limits }: Pick<Terms, "limits">): string {
  const tokens = limits?.["max-tokens"] ?? null;
  const validFor = limits?.["valid-for-seconds"] ?? null;
  const count =
    tokens === null
      ? null
      : `${new Intl.NumberFormat("en").format(tokens)} ${tokens === 1 ? "token" : "tokens"} at most`;
  const time = validFor === null ? null : `Usable for ${formatDuration(validFor)}`;
  return [time, count].filter(Boolean).join(", ") || "None";
}
