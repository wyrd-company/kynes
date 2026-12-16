// The words the interface uses for the token specification's terms, one name for each thing.

import type { SubjectKind } from "@/lib/api";

export const SUBJECT_KINDS: { value: SubjectKind; label: string; hint: string }[] = [
  { value: "t3-thread", label: "T3 Code thread", hint: "The thread's id, as T3 Code shows it." },
  { value: "dagu-workflow", label: "Dagu workflow", hint: "The workflow's DAG name." },
  { value: "dagu-run", label: "Dagu run", hint: "The DAG name and the run id, as <DAG name>/<run id>." },
  { value: "other", label: "Other", hint: "Any identifier the holder will state." },
];

export function subjectKindLabel(kind: SubjectKind): string {
  return SUBJECT_KINDS.find((entry) => entry.value === kind)?.label ?? kind;
}
