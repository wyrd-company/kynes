import { cn } from "@/lib/utils";
import { type Stretch, segments } from "@/lib/visible";

/**
 * Untrusted text with every character that cannot be seen shown as a mark naming its code point, so the operator sees what the text holds. `multiline`
 * keeps line feeds as line breaks. `exact` is where the text differs from one beside it that can look the same, and all that can be taken for something
 * else is marked there. The text is isolated from its neighbours' direction.
 */
export function VisibleText({
  text,
  multiline = false,
  exact,
  className,
}: {
  text: string;
  multiline?: boolean;
  exact?: Stretch;
  className?: string;
}) {
  const parts = segments(text, multiline ? "\n" : "", exact);
  return (
    <bdi className={cn(multiline && "whitespace-pre-wrap", className)}>
      {parts.map((part) =>
        "mark" in part ? (
          <span key={part.at} title={`${part.name} (${part.mark})`}>
            {part.shown}
            <span className="bg-mark-muted text-mark mx-px rounded-sm border border-current/40 px-1 font-mono text-[0.8em] whitespace-nowrap">
              {part.mark}
              <span className="sr-only"> ({part.name})</span>
            </span>
          </span>
        ) : (
          <span key={part.at}>{part.text}</span>
        ),
      )}
    </bdi>
  );
}
