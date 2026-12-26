import { Link, type LinkProps } from "@tanstack/react-router";
import { ArrowLeftIcon } from "lucide-react";
import type { ReactNode } from "react";
import { Button } from "@/components/ui/button";

/** The way back from a view that another one opened. */
export function BackLink({ children, ...to }: Pick<LinkProps, "to" | "params"> & { children: ReactNode }) {
  return (
    <p className="mb-4">
      <Link
        {...to}
        className="text-muted-foreground hover:text-foreground focus-visible:outline-ring inline-flex min-h-11 items-center gap-1.5 rounded-sm text-sm wrap-anywhere underline-offset-4 hover:underline focus-visible:outline-2 focus-visible:outline-offset-2"
      >
        <ArrowLeftIcon aria-hidden className="size-4 shrink-0" />
        {children}
      </Link>
    </p>
  );
}

/** Goes back to the editor that opened an in-place form. */
export function FormBackButton({ children, onClick }: { children: ReactNode; onClick: () => void }) {
  return (
    <p className="mb-4">
      <Button variant="ghost" size="sm" className="text-muted-foreground -ml-2.5" onClick={onClick}>
        <ArrowLeftIcon aria-hidden />
        {children}
      </Button>
    </p>
  );
}
