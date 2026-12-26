import { Badge } from "@/components/ui/badge";
import type { RequestStatus } from "@/lib/api";

const BADGES = {
  pending: { variant: "info", text: "Pending" },
  issuing: { variant: "warning", text: "Token not stored" },
  approved: { variant: "success", text: "Approved" },
  denied: { variant: "destructive", text: "Denied" },
  interrupted: { variant: "secondary", text: "Interrupted" },
} as const;

/** Where a request stands. */
export function RequestStatusBadge({ status, className }: { status: RequestStatus; className?: string }) {
  const { variant, text } = BADGES[status];
  return (
    <Badge variant={variant} className={className}>
      {text}
    </Badge>
  );
}

/**
 * What an operator did to a decided request, for the front of the time they did it. An interrupted one is not called approved, because that
 * reads as if it had a token.
 */
export function decisionWord(status: RequestStatus): string {
  if (status === "denied") return "Denied";
  return status === "interrupted" ? "Signing started" : "Approved";
}
