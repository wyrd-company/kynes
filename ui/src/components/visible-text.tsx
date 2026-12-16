import { cn } from "@/lib/utils";
import { segments } from "@/lib/visible";

/**
 * Untrusted text with every hidden character shown as a mark naming its code point, so the operator sees what the text holds. `multiline` keeps line feeds as line breaks. The text is isolated from its neighbours' direction.
 */
export function VisibleText({
  text,
  multiline = false,
  className,
}: {
  text: string;
  multiline?: boolean;
  className?: string;
}) {
  const parts = segments(text, multiline ? "\n" : "");
  return (
    <bdi className={cn(multiline && "whitespace-pre-wrap", className)}>
      {parts.map((part) =>
        "mark" in part ? (
          <span
            key={part.at}
            title={`${part.name} (${part.mark})`}
            className="bg-mark-muted text-mark mx-px rounded-sm border border-current/40 px-1 font-mono text-[0.8em] whitespace-nowrap"
          >
            {part.mark}
            <span className="sr-only"> ({part.name})</span>
          </span>
        ) : (
          <span key={part.at}>{part.text}</span>
        ),
      )}
    </bdi>
  );
}
