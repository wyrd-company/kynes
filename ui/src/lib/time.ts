// Time to live, expiry and how times are shown. The service speaks RFC 3339 in UTC to the second; the operator reads their browser's local time.

export type Ttl = "1h" | "8h" | "24h" | "7d" | "date" | "none";

export const PRESETS: { value: Ttl; label: string; hours?: number }[] = [
  { value: "1h", label: "1 hour", hours: 1 },
  { value: "8h", label: "8 hours", hours: 8 },
  { value: "24h", label: "24 hours", hours: 24 },
  { value: "7d", label: "7 days", hours: 24 * 7 },
  { value: "date", label: "Until a date" },
  { value: "none", label: "No expiry" },
];

export const DEFAULT_TTL: Ttl = "24h";

/**
 * The expiry a time to live gives at `now`, or `null` for none. `date` is the value of a `datetime-local` input, in local time; an empty or unreadable one gives `undefined`, which is not yet a choice.
 */
export function expiryFor(ttl: Ttl, date: string, now: Date): Date | null | undefined {
  if (ttl === "none") return null;
  if (ttl === "date") {
    if (!date) return undefined;
    const at = new Date(date);
    return Number.isNaN(at.getTime()) ? undefined : at;
  }
  const hours = PRESETS.find((preset) => preset.value === ttl)?.hours ?? 24;
  return new Date(now.getTime() + hours * 3_600_000);
}

/** RFC 3339 in UTC to the second, as the service takes it. */
export function toWire(at: Date): string {
  return `${at.toISOString().slice(0, 19)}Z`;
}

/** The value a `datetime-local` input shows for `at`, in local time to the minute. */
export function toLocalInput(at: Date): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${at.getFullYear()}-${pad(at.getMonth() + 1)}-${pad(at.getDate())}T${pad(at.getHours())}:${pad(at.getMinutes())}`;
}

const dateTime = new Intl.DateTimeFormat(undefined, {
  weekday: "short",
  year: "numeric",
  month: "short",
  day: "numeric",
  hour: "numeric",
  minute: "2-digit",
  timeZoneName: "short",
});

/** A time in the browser's locale and time zone, with the zone named. */
export function formatDateTime(at: Date | string): string {
  return dateTime.format(typeof at === "string" ? new Date(at) : at);
}

const relative = new Intl.RelativeTimeFormat(undefined, { numeric: "always" });

/** How far `at` is from `now`, such as "in 23 hours" or "3 days ago". */
export function formatRelative(at: Date | string, now: Date): string {
  const seconds = ((typeof at === "string" ? new Date(at) : at).getTime() - now.getTime()) / 1000;
  const units: [Intl.RelativeTimeFormatUnit, number][] = [
    ["day", 86_400],
    ["hour", 3_600],
    ["minute", 60],
  ];
  for (const [unit, size] of units) {
    if (Math.abs(seconds) >= size) return relative.format(Math.round(seconds / size), unit);
  }
  return relative.format(Math.round(seconds), "second");
}
