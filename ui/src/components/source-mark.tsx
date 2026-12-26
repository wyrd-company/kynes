import type { TermSource } from "@/lib/token-form";

export function SourceMark({
  source,
  label,
  reserve = false,
}: {
  source?: TermSource;
  label?: string;
  reserve?: boolean;
}) {
  if (!source) return reserve ? <span aria-hidden className="inline-block h-6 align-middle" /> : null;
  return source === "agent" ? (
    <span className="text-foreground ml-1 inline-flex h-6 items-center rounded border border-current px-1.5 align-middle text-sm font-semibold whitespace-nowrap">
      {label ?? "From agent"}
    </span>
  ) : (
    <span className="text-muted-foreground ml-1 inline-flex h-6 items-center align-middle text-sm font-normal whitespace-nowrap">
      From template
    </span>
  );
}
