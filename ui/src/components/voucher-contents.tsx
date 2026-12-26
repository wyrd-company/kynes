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

export function VoucherLimitsSummary({ limits }: { limits: VoucherLimits }) {
  const count = limits["max-tokens"];
  const duration = limits["valid-for-seconds"];
  const date = limits["expires-at"];
  return (
    <ul className="grid gap-1">
      <li>{count === null ? "No count limit" : `At most ${count} ${count === 1 ? "token" : "tokens"}`}</li>
      <li>
        {duration !== null ? `Usable for ${formatDuration(duration)} from creation` : !date && "No time limit"}
        {date && <span className="block">Usable until {formatDateTime(date)}</span>}
      </li>
    </ul>
  );
}
