import type { ProposedVoucher, Template, VoucherTerms } from "@/lib/api";
import { formFromTerms, type TemplateForm } from "@/lib/template-form";
import { DEFAULT_DURATION, expiryFor, type Ttl, toLocalInput, toWire } from "@/lib/time";
import {
  type Errors,
  emptyGrant,
  errorKeyFor,
  filledRows,
  labelError,
  otherDuration,
  proposalTerms,
  rowField,
  type TermsForm,
} from "@/lib/token-form";

export interface VoucherForm extends TermsForm {
  lifetime: number | "none";
  otherLifetime?: number;
  validFor: Ttl;
  otherValidFor?: number;
  date: string;
  maxTokens: string;
  exactExpiresAt?: string;
}

export function voucherForm(template?: Template): VoucherForm {
  const defaults = {
    date: "",
    lifetime: DEFAULT_DURATION,
    validFor: DEFAULT_DURATION,
    maxTokens: "1",
  };
  if (!template)
    return {
      ...defaults,
      label: "",
      choice: false,
      choiceDelegable: false,
      rows: [emptyGrant()],
    };
  const { scope: _scope, name: _name, ...terms } = formFromTerms(template, template);
  return {
    ...terms,
    date: "",
    lifetime: terms.lifetime ?? "none",
    validFor: template.limits ? (terms.validFor ?? "none") : defaults.validFor,
    maxTokens: template.limits ? terms.maxTokens : defaults.maxTokens,
  };
}

export function voucherRequestForm(request: ProposedVoucher) {
  const { terms, source } = proposalTerms(request);
  const limits = request.limits;
  const lifetime = request["lifetime-seconds"];
  const validFor = limits?.["valid-for-seconds"];
  const expiresAt = limits?.["expires-at"];
  const supplied = new Set(request.template?.supplied);
  const from = (field: string) => (supplied.has(field) ? ("agent" as const) : ("template" as const));
  const form: VoucherForm = {
    ...terms,
    lifetime: lifetime ?? "none",
    otherLifetime: otherDuration(lifetime),
    validFor: validFor ?? (expiresAt ? "date" : "none"),
    otherValidFor: otherDuration(validFor),
    date: expiresAt ? toLocalInput(new Date(expiresAt)) : "",
    exactExpiresAt: expiresAt ?? undefined,
    maxTokens: limits?.["max-tokens"]?.toString() ?? "",
  };
  return {
    form,
    source: source && {
      label: source.label,
      "operator-choice": source.choice,
      lifetime: source.lifetime,
      validFor: expiresAt ? from("limits.expires-at") : validFor != null ? from("limits.valid-for-seconds") : undefined,
      maxTokens: limits?.["max-tokens"] != null ? from("limits.max-tokens") : undefined,
    },
  };
}

function voucherExpiry(form: VoucherForm, now: Date) {
  return form.exactExpiresAt ? new Date(form.exactExpiresAt) : expiryFor(form.validFor, form.date, now);
}

export function voucherTemplate(form: VoucherForm): TemplateForm {
  const { date: _date, exactExpiresAt: _exact, validFor, rows, ...terms } = form;
  return {
    ...terms,
    rows: rows.map(({ source: _source, ...row }) => row),
    scope: "personal",
    name: "",
    validFor: validFor === "date" ? null : validFor,
  };
}

export function voucherErrors(form: VoucherForm, now: Date): Errors {
  const errors: Errors = {};
  const label = labelError(form.label, "Give the voucher a label so you can find it later.");
  if (label) errors.label = label;
  for (const row of filledRows(form).grants) {
    if (!row.name.trim()) errors[rowField(row.key, "name")] = "Choose or type a grant name.";
    if (!row.value) errors[rowField(row.key, "value")] = "Give the grant a value.";
  }
  const max = form.maxTokens.trim();
  if (max && !(/^\d+$/.test(max) && Number.isSafeInteger(Number(max)) && Number(max) >= 1))
    errors.maxTokens = "Give a whole number of tokens, at least 1, or leave it empty for no limit.";
  if (form.validFor === "none" && !max) errors.validFor = "Choose a time limit or a maximum number of tokens.";
  if (form.validFor === "date") {
    const at = voucherExpiry(form, now);
    if (!at || at <= now) errors.date = "Choose a date and time in the future.";
  }
  return errors;
}

export function toVoucher(form: VoucherForm): VoucherTerms {
  const { grants, directives } = filledRows(form);
  const at = form.validFor === "date" ? voucherExpiry(form, new Date()) : null;
  return {
    label: form.label,
    "operator-choice": form.choice ? { delegable: form.choiceDelegable } : null,
    grants: grants.map((row) => ({
      name: row.name.trim(),
      value: row.value,
      delegable: row.delegable,
    })),
    directives: directives.map((row) => row.text),
    "lifetime-seconds": typeof form.lifetime === "number" ? form.lifetime : null,
    limits: {
      "max-tokens": form.maxTokens.trim() ? Number(form.maxTokens) : null,
      "valid-for-seconds": typeof form.validFor === "number" ? form.validFor : null,
      "expires-at": at ? toWire(at) : null,
    },
  };
}

export function voucherErrorKey(field: string | undefined, form: VoucherForm): string {
  if (field === "limits.max-tokens") return "maxTokens";
  if (field === "limits.expires-at") return "date";
  if (field?.startsWith("limits")) return "validFor";
  if (field === "lifetime-seconds") return "lifetime";
  return errorKeyFor(field, form);
}

/** Possible matches for an unanswered creation, using the approved terms and the limit as entered. */
export function matchesVoucher(entry: VoucherTerms, submitted: VoucherTerms): boolean {
  function content(terms: VoucherTerms) {
    return [
      terms.label,
      terms["operator-choice"]?.delegable ?? null,
      terms.grants.map(({ name, value, delegable }) => [name, value, delegable]),
      terms.directives,
      terms["lifetime-seconds"],
      terms.limits["max-tokens"],
      terms.limits["valid-for-seconds"],
      // A duration also gets a calculated end time when it is stored.
      terms.limits["valid-for-seconds"] === null ? terms.limits["expires-at"] : null,
    ];
  }
  return JSON.stringify(content(entry)) === JSON.stringify(content(submitted));
}
