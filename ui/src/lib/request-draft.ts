import { useCallback, useEffect, useState } from "react";
import type { RequestEntry, TokenRequest } from "@/lib/api";
import type { TemplateForm } from "@/lib/template-form";
import { filledRows, type TokenForm } from "@/lib/token-form";
import type { VoucherForm } from "@/lib/voucher-form";

type Form = TokenForm | TemplateForm | VoucherForm;

export function draftContent(form: Form, destination?: string) {
  const { grants, directives } = filledRows(form);
  const terms = [
    form.label,
    form.choice ? form.choiceDelegable : null,
    grants.map(({ name, value, delegable, leftBlank }) => [name, value, delegable, Boolean(leftBlank)]),
    directives.map(({ text }) => text),
  ];
  if ("ttl" in form) {
    return JSON.stringify([terms, form.kind, form.id, form.ttl, form.ttl === "date" ? form.date : null]);
  }
  const limit = "date" in form && form.validFor === "date" ? form.date : null;
  const name = "name" in form && (!destination || destination === "new") ? [form.name, form.scope] : null;
  return JSON.stringify([terms, form.lifetime, form.validFor, form.maxTokens, limit, name, destination]);
}

export function matchesToken(approved: TokenRequest, sent: TokenRequest) {
  function content(entry: TokenRequest) {
    return [
      entry.label,
      entry.subject.kind,
      entry.subject.id,
      entry["operator-choice"]?.delegable ?? null,
      (entry.grants ?? []).map(({ name, value, delegable }) => [name, value, delegable]),
      entry.directives,
      entry["lifetime-seconds"] ?? null,
      entry["expires-at"] ? new Date(entry["expires-at"]).getTime() : null,
    ];
  }
  return JSON.stringify(content(approved)) === JSON.stringify(content(sent));
}

/** A request draft is this page's changes that have yet to be decided here or saved as a template. */
export function useRequestDraft(entry: RequestEntry | undefined, operator: string | undefined, readAt: number) {
  const [written, setWritten] = useState<{ initial: string; current: string }>();
  const [saved, setSaved] = useState<string>();
  const [decidedHere, setDecidedHere] = useState(false);
  const [attempt, setAttempt] = useState<{
    readAt: number;
    written: string | undefined;
    matches: (entry: RequestEntry) => boolean;
  }>();
  const observe = useCallback((initial: Form, current: Form, initialDestination?: string, destination?: string) => {
    const next = { initial: draftContent(initial, initialDestination), current: draftContent(current, destination) };
    setWritten((old) => (old?.initial === next.initial && old.current === next.current ? old : next));
  }, []);
  const checked = attempt !== undefined && readAt !== attempt.readAt;
  const accountedFor = Boolean(
    checked &&
      entry &&
      entry["decided-by"] === operator &&
      entry["presented-voucher-id"] === null &&
      attempt.written === written?.current &&
      attempt.matches(entry),
  );
  useEffect(() => {
    if (!checked) return;
    if (accountedFor) setDecidedHere(true);
    setAttempt(undefined);
  }, [checked, accountedFor]);
  return {
    hasDraft:
      !decidedHere &&
      !accountedFor &&
      written !== undefined &&
      written.current !== written.initial &&
      written.current !== saved,
    observe,
    saved: () => setSaved(written?.current),
    decided: () => setDecidedHere(true),
    expect: (matches: (entry: RequestEntry) => boolean) => setAttempt({ readAt, written: written?.current, matches }),
  };
}

export type RequestDraft = ReturnType<typeof useRequestDraft>;
