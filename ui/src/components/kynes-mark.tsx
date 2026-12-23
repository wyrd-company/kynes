import logoLight from "@/assets/logo.svg";
import logoDark from "@/assets/logo-dark.svg";
import { cn } from "@/lib/utils";

/** The official Kynes nested-seal mark, switching between the light and dark variants with the system scheme. */
export function KynesMark({ className }: { className?: string }) {
  return (
    <picture className="inline-flex shrink-0">
      <source media="(prefers-color-scheme: dark)" srcSet={logoDark} />
      <img src={logoLight} alt="" aria-hidden width={24} height={24} className={cn("size-6", className)} />
    </picture>
  );
}

/** Public issue tracker URL for reporting problems from the web interface. */
export const REPORT_ISSUE_URL = "https://github.com/wyrd-company/kynes/issues/new";
