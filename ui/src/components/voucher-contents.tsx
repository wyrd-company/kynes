import { Badge } from "@/components/ui/badge";
import type { VoucherEntry, VoucherLimits, VoucherState } from "@/lib/api";
import { formatDateTime, formatDuration, formatRelative } from "@/lib/time";

const STATE = {
  live: { label: "Live", variant: "success" },
  "used-up": { label: "Used up", variant: "secondary" },
  expired: { label: "Expired", variant: "secondary" },
  cancelled: { label: "Cancelled", variant: "destructive" },
} as const;

export function VoucherStateBadge({ state }: { state: VoucherState }) {
  return <Badge variant={STATE[state].variant}>{STATE[state].label}</Badge>;
}

export function voucherUses(entry: VoucherEntry) {
  const max = entry.limits["max-tokens"];
  return max === null ? `${entry["tokens-used"]} used · No count limit` : `${entry["tokens-used"]} of ${max} used`;
}

export function voucherTime(entry: VoucherEntry, now: Date) {
  const end = entry.limits["expires-at"];
  if (!end) return "No time limit";
  if (entry.state === "cancelled" || entry.state === "used-up") return `Time limit ${formatDateTime(end)}`;
  if (entry.state === "expired") return `Expired ${formatRelative(end, now)}`;
  return `Ends ${formatRelative(end, now)}`;
}

export function VoucherLimitsSummary({
  limits,
  from = "creation",
  approvedAt,
  missing,
}: {
  limits: Partial<VoucherLimits> | null;
  from?: "creation" | "approval";
  approvedAt?: string | null;
  missing?: string;
}) {
  const count = limits?.["max-tokens"] ?? null;
  const duration = limits?.["valid-for-seconds"] ?? null;
  const date =
    limits?.["expires-at"] ??
    (duration !== null && approvedAt ? new Date(Date.parse(approvedAt) + duration * 1000).toISOString() : null);
  if (missing && count === null && duration === null && date === null) return <p>{missing}</p>;
  return (
    <ul className="grid gap-1">
      <li>{count === null ? "No count limit" : `At most ${count} ${count === 1 ? "token" : "tokens"}`}</li>
      <li>
        {duration !== null ? (
          <span>
            Usable for {formatDuration(duration)} from {from}
          </span>
        ) : (
          !date && "No time limit"
        )}
        {date && <span className="block">Usable until {formatDateTime(date)}</span>}
      </li>
    </ul>
  );
}
