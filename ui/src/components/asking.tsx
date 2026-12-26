import { CircleAlertIcon } from "lucide-react";
import { type ReactNode, useEffect, useRef } from "react";
import { Alert } from "@/components/ui/alert";

/** A notice that needs an answer, so it takes the focus, and takes it again when it is about something else. */
export function Asking({ about, children }: { about: string | number; children: ReactNode }) {
  const notice = useRef<HTMLDivElement>(null);
  // biome-ignore lint/correctness/useExhaustiveDependencies: only another subject asks again.
  useEffect(() => notice.current?.focus(), [about]);
  return (
    <Alert ref={notice} tabIndex={-1} variant="warning" className="outline-none">
      <CircleAlertIcon aria-hidden />
      {children}
    </Alert>
  );
}
