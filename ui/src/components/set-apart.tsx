import type { ReactNode } from "react";

/** What cannot be undone, in a row that wraps: behind a line and a wider gap than there is between the everyday actions before it, and on a phone under them. */
export function SetApart({ children }: { children: ReactNode }) {
  return (
    <div className="max-sm:mt-1 max-sm:basis-full max-sm:border-t max-sm:pt-4 sm:ml-3 sm:border-l sm:pl-5">
      {children}
    </div>
  );
}
