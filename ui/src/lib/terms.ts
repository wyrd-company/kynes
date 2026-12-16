// The words the interface uses for the token specification's terms, one name for each thing.

import type { SubjectKind } from "@/lib/api";

export const SUBJECT_KINDS: { value: SubjectKind; label: string; hint: string }[] = [
  {
    value: "t3-thread",
    label: "T3 Code thread",
    hint: "The thread's id, as T3 Code shows it. You can paste what kynes whoami prints.",
  },
  {
    value: "dagu-workflow",
    label: "Dagu workflow",
    hint: "The workflow's DAG name. You can paste what kynes whoami prints.",
  },
  {
    value: "dagu-run",
    label: "Dagu run",
    hint: "The DAG name and the run id, as <DAG name>/<run id>. You can paste what kynes whoami prints.",
  },
  {
    value: "other",
    label: "Other",
    hint: "Any identifier the holder will state. You can paste what kynes whoami prints.",
  },
];

export function subjectKindLabel(kind: SubjectKind): string {
  return SUBJECT_KINDS.find((entry) => entry.value === kind)?.label ?? kind;
}
