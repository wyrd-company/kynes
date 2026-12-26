import type { TermSource } from "@/lib/token-form";

export function SourceMark({ source, label }: { source?: TermSource; label?: string }) {
  if (!source) return null;
  return source === "agent" ? (
    <span className="text-foreground ml-1 inline-block rounded border border-current px-1.5 text-sm font-semibold whitespace-nowrap">
      {label ?? "From agent"}
    </span>
  ) : (
    <span className="text-muted-foreground ml-1 text-sm font-normal whitespace-nowrap">From template</span>
  );
}
