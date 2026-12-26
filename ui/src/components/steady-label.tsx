import type { ReactNode } from "react";
import { cn } from "@/lib/utils";

/** A label that changes in a button that does not: it takes the room of the longest of `labels`, whichever of them is `shown`, and stands in its middle. */
export function SteadyLabel({ icon, labels, shown }: { icon?: ReactNode; labels: string[]; shown: string }) {
  return (
    <span className="inline-grid justify-items-center gap-[inherit]">
      {labels.map((label) => (
        <span
          key={label}
          aria-hidden={label !== shown || undefined}
          className={cn("inline-flex items-center gap-[inherit] [grid-area:1/1]", label !== shown && "invisible")}
        >
          {icon}
          {label}
        </span>
      ))}
    </span>
  );
}
