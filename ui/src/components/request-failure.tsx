import { CircleAlertIcon } from "lucide-react";
import { type ReactNode, useEffect, useRef } from "react";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";

export interface RequestFailure {
  action: "approve" | "deny";
  message: string;
  title: string;
  unconfirmed?: boolean;
}

export function RequestFailureNotice({ failure, children }: { failure: RequestFailure; children?: ReactNode }) {
  const notice = useRef<HTMLDivElement>(null);
  useEffect(() => {
    notice.current?.focus();
  }, []);
  return (
    <Alert ref={notice} tabIndex={-1} variant="destructive" className="my-3 min-w-0 wrap-anywhere">
      <CircleAlertIcon aria-hidden />
      <AlertTitle className="line-clamp-none">{failure.title}</AlertTitle>
      <AlertDescription>
        <p>{failure.message}</p>
        {children}
      </AlertDescription>
    </Alert>
  );
}
