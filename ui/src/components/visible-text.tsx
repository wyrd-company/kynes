import { cn } from "@/lib/utils";
import { type Stretch, segments } from "@/lib/visible";

// Copies what the text holds. Beside each mark, which cannot be selected, are the characters that it stands for, so what is selected is the text. A
// browser would write a no-break space as a plain one, though, and send along the styles that keep those characters out of sight.
document.addEventListener("copy", (event) => {
  const selection = document.getSelection();
  if (!selection || ![...document.querySelectorAll("[data-mark]")].some((mark) => selection.containsNode(mark, true)))
    return;
  event.clipboardData?.setData("text/plain", selection.toString());
  event.preventDefault();
});

/**
 * Untrusted text with every character that cannot be seen shown as a mark naming its code point, so the operator sees what the text holds. `multiline`
 * keeps line feeds as line breaks. `exact` is where the text differs from one beside it that can look the same, and all that can be taken for something
 * else is marked there. The text is isolated from its neighbours' direction. Copying it gives the text itself, and a screen reader reads the marks.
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
      {parts.map((part, index) =>
        "mark" in part ? (
          <span key={part.at} data-mark title={`${part.name} (${part.mark})`}>
            {part.shown}
            <span className="select-none bg-mark-muted text-mark mx-px rounded-sm border border-current/40 px-1 font-mono text-sm whitespace-nowrap">
              {part.mark}
              <span className="sr-only"> ({part.name})</span>
            </span>
            {!part.shown && (
              <span aria-hidden className="inline-block text-[0px] leading-none whitespace-pre">
                {text.slice(part.at, parts[index + 1]?.at)}
              </span>
            )}
          </span>
        ) : (
          <span key={part.at}>{part.text}</span>
        ),
      )}
    </bdi>
  );
}
