// The new-token form's state, and how it becomes a token request and takes the service's errors back. Kept apart from the view so it can be tested without a browser. The template form shares what is about terms.

import type { ProposedToken, RequestTemplate, SubjectKind, Terms, TokenRequest } from "@/lib/api";
import { SUBJECT_KINDS } from "@/lib/terms";
import { DEFAULT_DURATION, DURATIONS, expiryFor, type Ttl, toLocalInput, toWire } from "@/lib/time";

export type TermSource = "agent" | "template";
type RowSources = Partial<Record<"name" | "value" | "delegable" | "text", TermSource>>;
type TokenSources = Partial<Record<"label" | "subject" | "choice" | "lifetime", TermSource>>;

export type Row = { source?: RowSources } & (
  | {
      key: string;
      type: "grant";
      name: string;
      value: string;
      delegable: boolean;
      /** The template that the row comes from leaves the value to whoever uses it. */
      leftBlank?: boolean;
    }
  | { key: string; type: "directive"; text: string }
);

/** What the token form and the template form have in common. */
export interface TermsForm {
  label: string;
  choice: boolean;
  choiceDelegable: boolean;
  rows: Row[];
}

export interface TokenForm extends TermsForm {
  source?: TokenSources;
  kind: SubjectKind;
  id: string;
  ttl: Ttl;
  /** A duration that the form started with and that is not among those always offered. It stays on offer. */
  otherDuration?: number;
  date: string;
  /** Original RFC 3339 instant from a submitted request, preserved until the operator edits the expiry. */
  exactExpiresAt?: string;
}

let nextKey = 0;
export function rowKey(): string {
  nextKey += 1;
  return `row-${nextKey}`;
}

export function emptyGrant(): Row {
  return {
    key: rowKey(),
    type: "grant",
    name: "",
    value: "",
    delegable: false,
  };
}

export function emptyDirective(): Row {
  return { key: rowKey(), type: "directive", text: "" };
}

export function emptyForm(): TokenForm {
  return {
    label: "",
    kind: "t3-thread",
    id: "",
    choice: false,
    choiceDelegable: false,
    rows: [emptyGrant()],
    ttl: DEFAULT_DURATION,
    date: "",
  };
}

/** `duration` when it is not among those always offered. */
export function otherDuration(duration: number | null | undefined): number | undefined {
  return duration == null || DURATIONS.includes(duration) ? undefined : duration;
}

/** The part of a form that a token request, a token and a template all fill in. A blank value is an empty one. */
export function termsForm(
  terms: Pick<TokenRequest, "label" | "operator-choice" | "directives"> & {
    grants?: Terms["grants"];
  },
): TermsForm {
  return {
    label: terms.label,
    choice: Boolean(terms["operator-choice"]),
    choiceDelegable: Boolean(terms["operator-choice"]?.delegable),
    rows: [
      ...(terms.grants ?? []).map((grant) => ({
        key: rowKey(),
        type: "grant" as const,
        name: grant.name,
        value: grant.value ?? "",
        delegable: grant.delegable,
        leftBlank: grant.value === null,
      })),
      ...(terms.directives ?? []).map((text) => ({
        key: rowKey(),
        type: "directive" as const,
        text,
      })),
    ],
  };
}

/** Fills the form in from a template, which says everything but who the token is for. The voucher limits do not count for a token. */
export function formFromTemplate(template: Terms, subject: Pick<TokenForm, "kind" | "id">): TokenForm {
  const lifetime = template["lifetime-seconds"];
  return {
    ...termsForm(template),
    kind: subject.kind,
    id: subject.id,
    ttl: lifetime ?? "none",
    otherDuration: otherDuration(lifetime),
    date: "",
  };
}

/** Prefills the token form from a submitted token request so an operator can review and edit every field. */
export function formFromRequest(request: ProposedToken): TokenForm {
  const expiresAt = request["expires-at"];
  const parsedExpiry = expiresAt ? new Date(expiresAt) : null;
  const validExpiry = parsedExpiry && !Number.isNaN(parsedExpiry.getTime()) ? parsedExpiry : null;
  const { terms, source } = proposalTerms(request);
  return {
    ...terms,
    source: source ? { ...source, subject: "agent" } : undefined,
    kind: request.subject.kind,
    id: request.subject.id,
    ttl: request["lifetime-seconds"] ?? (validExpiry ? "date" : "none"),
    otherDuration: otherDuration(request["lifetime-seconds"]),
    date: validExpiry ? toLocalInput(validExpiry) : "",
    exactExpiresAt: validExpiry && expiresAt ? expiresAt : undefined,
  };
}

/** The submitted terms and the provenance of each field when a template contributed. */
export function proposalTerms(
  request: Parameters<typeof termsForm>[0] & {
    template?: RequestTemplate;
    "expires-at"?: string | null;
  },
) {
  const terms = termsForm(request);
  let source: TokenSources | undefined;
  if (request.template) {
    source = {};
    const supplied = new Set(request.template.supplied);
    const from = (field: string): TermSource => (supplied.has(field) ? "agent" : "template");
    source.label = from("label");
    if (request["operator-choice"]) source.choice = from("operator-choice");
    source.lifetime = from(request["expires-at"] ? "expires-at" : "lifetime-seconds");
    let grant = 0;
    let directive = 0;
    for (const row of terms.rows) {
      if (row.type === "grant") {
        const path = `grants[${grant++}]`;
        const whole = from(path);
        row.source = {
          name: whole,
          value: row.leftBlank ? undefined : supplied.has(`${path}.value`) ? "agent" : whole,
          delegable: whole,
        };
      } else {
        row.source = { text: from(`directives[${directive++}]`) };
      }
    }
  }
  return { terms, source };
}

/** The expiry a form represents at `now`, preserving an unedited request's exact instant (including seconds and DST offset). */
export function formExpiry(form: TokenForm, now: Date): Date | null | undefined {
  if (form.ttl === "date" && form.exactExpiresAt) {
    const exact = new Date(form.exactExpiresAt);
    return Number.isNaN(exact.getTime()) ? undefined : exact;
  }
  return expiryFor(form.ttl, form.date, now);
}

/**
 * What the subject's kind and id become when `text` is typed or pasted into the Id field. A leading `<kind>:` of a known kind, as `kynes whoami` prints an identity, sets the kind and the rest is the id. Only that one leading kind is taken off: the rest may hold colons of its own, such as a T3 Code thread id.
 */
export function subjectFromInput(kind: SubjectKind, text: string): { kind: SubjectKind; id: string } {
  const trimmed = text.trimStart();
  for (const known of SUBJECT_KINDS) {
    const prefix = `${known.value}:`;
    if (trimmed.startsWith(prefix)) return { kind: known.value, id: trimmed.slice(prefix.length).trimEnd() };
  }
  return { kind, id: text };
}

/** Where an error shows: a field of the form, a field of one row, or the form as a whole. */
export type ErrorKey = string;
export const rowField = (key: string, part: "name" | "value" | "text") => `${key}:${part}`;

export type Errors = Record<ErrorKey, string>;

function isBlank(row: Row): boolean {
  return row.type === "grant" ? !row.name.trim() && !row.value : !row.text;
}

/** The rows that go into the request: a row left entirely blank is not part of it. */
export function filledRows(form: Pick<TermsForm, "rows">) {
  const rows = form.rows.filter((row) => !isBlank(row));
  return {
    grants: rows.filter((row): row is Extract<Row, { type: "grant" }> => row.type === "grant"),
    directives: rows.filter((row): row is Extract<Row, { type: "directive" }> => row.type === "directive"),
  };
}

/** What is wrong with a label, or nothing. `missing` is what to say when there is none. */
export function labelError(label: string, missing: string): string | undefined {
  if (!label.trim()) return missing;
  return [...label].length > 200 ? "The label is 200 characters at most." : undefined;
}

/** The checks the interface makes before it asks the service, so the operator hears of an empty field when they leave it. The service checks everything again. */
export function localErrors(form: TokenForm, now: Date): Errors {
  const errors: Errors = {};
  const label = labelError(form.label, "Give the token a label, so you can find it in your tokens.");
  if (label) errors.label = label;
  if (!form.id.trim()) errors["subject.id"] = "Give the id of the thread, workflow or run that will hold the token.";
  else if (form.kind === "dagu-run" && !/^[^/]+\/.+$/.test(form.id))
    errors["subject.id"] = "A Dagu run id is <DAG name>/<run id>.";
  for (const row of form.rows) {
    if (row.type !== "grant" || (!row.leftBlank && isBlank(row))) continue;
    if (!row.name.trim()) errors[rowField(row.key, "name")] = "Choose or type a grant name.";
    if (!row.value) errors[rowField(row.key, "value")] = "Give the grant a value.";
  }
  if (form.ttl === "date") {
    const at = formExpiry(form, now);
    if (!at) errors["expires-at"] = "Choose the date and time the token expires.";
    else if (at.getTime() <= now.getTime()) errors["expires-at"] = "Choose a time in the future.";
  }
  return errors;
}

/** The token request the form describes. A duration is sent as one, and only a chosen date as a time. */
export function toRequest(form: TokenForm): TokenRequest {
  const { grants, directives } = filledRows(form);
  const chosen = form.ttl === "date" ? formExpiry(form, new Date()) : null;
  return {
    label: form.label,
    subject: { kind: form.kind, id: form.id },
    "operator-choice": form.choice ? { delegable: form.choiceDelegable } : null,
    grants: grants.map((row) => ({
      name: row.name.trim(),
      value: row.value,
      delegable: row.delegable,
    })),
    directives: directives.map((row) => row.text),
    "expires-at": chosen ? toWire(chosen) : null,
    "lifetime-seconds": typeof form.ttl === "number" ? form.ttl : null,
  };
}

/** A sentence from the service's reason, which may start in lower case and lack its full stop. */
export function sentence(message: string): string {
  const text = message.trim();
  if (!text) return text;
  const first = text[0].toUpperCase() + text.slice(1);
  return /[.!?]$/.test(first) ? first : `${first}.`;
}

/** Where the service's `field` for a request built by {@link toRequest} shows in the form. */
export function errorKeyFor(field: string | undefined, form: Pick<TermsForm, "rows">): ErrorKey {
  if (!field) return "form";
  const { grants, directives } = filledRows(form);
  const grant = /^grants\[(\d+)\](?:\.(\w+))?/.exec(field);
  if (grant) {
    const row = grants[Number(grant[1])];
    if (!row) return "form";
    return rowField(row.key, grant[2] === "value" ? "value" : "name");
  }
  const directive = /^directives\[(\d+)\]/.exec(field);
  if (directive) {
    const row = directives[Number(directive[1])];
    return row ? rowField(row.key, "text") : "form";
  }
  if (field === "label") return "label";
  if (field === "subject.kind") return "subject.kind";
  if (field.startsWith("subject")) return "subject.id";
  if (field.startsWith("operator-choice")) return "operator-choice";
  if (field.startsWith("expires-at") || field.startsWith("lifetime-seconds")) return "expires-at";
  return "form";
}
