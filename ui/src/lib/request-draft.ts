import { useCallback, useState } from "react";
import { filledRows, type TermsForm } from "@/lib/token-form";

type Form = TermsForm & { source?: unknown };

function content({ source: _source, rows, ...fields }: Form, destination?: string) {
  const { grants, directives } = filledRows({ rows });
  return JSON.stringify([
    fields,
    grants.map(({ name, value, delegable }) => ({ name, value, delegable })),
    directives.map(({ text }) => text),
    destination,
  ]);
}

/** A request draft is this page's changes that have yet to be decided here or saved as a template. */
export function useRequestDraft() {
  const [written, setWritten] = useState<{ initial: string; current: string }>();
  const [saved, setSaved] = useState<string>();
  const [decidedHere, setDecidedHere] = useState(false);
  const observe = useCallback((initial: Form, current: Form, initialDestination?: string, destination?: string) => {
    const next = { initial: content(initial, initialDestination), current: content(current, destination) };
    setWritten((old) => (old?.initial === next.initial && old.current === next.current ? old : next));
  }, []);
  return {
    hasDraft: !decidedHere && written !== undefined && written.current !== (saved ?? written.initial),
    observe,
    saved: () => setSaved(written?.current),
    decided: () => setDecidedHere(true),
  };
}

export type RequestDraft = ReturnType<typeof useRequestDraft>;
