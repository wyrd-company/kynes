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
