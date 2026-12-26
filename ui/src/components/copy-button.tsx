import { CheckIcon, CopyIcon } from "lucide-react";
import { useEffect, useState } from "react";
import { toast } from "sonner";
import { SteadyLabel } from "@/components/steady-label";
import { Button } from "@/components/ui/button";

/** Copies `value` to the clipboard, and says so. `label` names what is copied, such as "token". */
export function CopyButton({
  value,
  label,
  className,
  variant = "outline",
  inlineError = false,
}: {
  value: string;
  label: string;
  className?: string;
  variant?: "outline" | "default" | "ghost";
  inlineError?: boolean;
}) {
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState<string>();
  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(false), 2000);
    return () => clearTimeout(timer);
  }, [copied]);

  async function copy() {
    setError(undefined);
    try {
      await navigator.clipboard.writeText(value);
      setCopied(true);
      toast.success(`Copied the ${label}.`);
    } catch {
      const message = `The browser did not allow copying. Select the ${label} text and copy it yourself.`;
      if (inlineError) setError(message);
      else toast.error(message, { duration: Infinity });
    }
  }

  return (
    <>
      <Button type="button" size="sm" variant={variant} className={className} onClick={copy}>
        <SteadyLabel
          icon={copied ? <CheckIcon aria-hidden /> : <CopyIcon aria-hidden />}
          labels={[`Copy ${label}`, "Copied"]}
          shown={copied ? "Copied" : `Copy ${label}`}
        />
      </Button>
      {inlineError && (
        <div aria-live="polite" className="mt-2 min-h-5 text-sm text-destructive">
          {error}
        </div>
      )}
    </>
  );
}
