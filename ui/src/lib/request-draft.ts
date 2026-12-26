import { useCallback, useEffect, useState } from "react";
import type { RequestEntry, Terms, TokenRequest } from "@/lib/api";
import { differences, formFromTokenForm, type TemplateForm, toTerms } from "@/lib/template-form";
import { filledRows, type TokenForm } from "@/lib/token-form";
import { type VoucherForm, voucherTemplate } from "@/lib/voucher-form";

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

/** The parts of a request which saving terms to a separate template cannot record. */
function outsideTemplate(form: Form, destination?: string) {
  if ("ttl" in form) return JSON.stringify([form.kind, form.id, form.ttl === "date" ? form.date : null]);
  if ("date" in form) return JSON.stringify(form.validFor === "date" ? form.date : null);
  return JSON.stringify([destination, destination === "new" ? [form.name, form.scope] : null]);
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
  const [written, setWritten] = useState<{ initial: string; current: string; templateTerms: Terms | null }>();
  const [saved, setSaved] = useState<Terms>();
  const [decidedHere, setDecidedHere] = useState(false);
  const [attempt, setAttempt] = useState<{
    readAt: number;
    written: string | undefined;
    matches: (entry: RequestEntry) => boolean;
  }>();
  const observe = useCallback((initial: Form, current: Form, initialDestination?: string, destination?: string) => {
    const template =
      "ttl" in current ? formFromTokenForm(current) : "date" in current ? voucherTemplate(current) : current;
    const represented =
      template.lifetime !== null &&
      template.validFor !== null &&
      outsideTemplate(initial, initialDestination) === outsideTemplate(current, destination);
    const next = {
      initial: draftContent(initial, initialDestination),
      current: draftContent(current, destination),
      templateTerms: represented ? toTerms(template) : null,
    };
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
      !(saved && written.templateTerms && differences(written.templateTerms, saved).length === 0),
    observe,
    saved: setSaved,
    decided: () => setDecidedHere(true),
    expect: (matches: (entry: RequestEntry) => boolean) => setAttempt({ readAt, written: written?.current, matches }),
  };
}

export type RequestDraft = ReturnType<typeof useRequestDraft>;
