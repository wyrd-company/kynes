// Time to live, expiry and how times are shown. The service speaks RFC 3339 in UTC to the second; the operator reads their browser's local time.

const HOUR = 3_600;
const DAY = 24 * HOUR;

/** How long a token lasts: a number of seconds from its signing, until a date, or without an expiry. */
export type Ttl = number | "date" | "none";

/** The durations offered, in seconds. */
export const DURATIONS = [HOUR, 8 * HOUR, DAY, 7 * DAY];

export const DEFAULT_DURATION = DAY;

/**
 * The expiry a time to live gives a token signed at `now`, or `null` for none. `date` is the value of a `datetime-local` input, in local time; an empty or unreadable one gives `undefined`, which is not yet a choice.
 */
export function expiryFor(ttl: Ttl, date: string, now: Date): Date | null | undefined {
  if (ttl === "none") return null;
  if (typeof ttl === "number") return new Date(now.getTime() + ttl * 1000);
  if (!date) return undefined;
  const at = new Date(date);
  return Number.isNaN(at.getTime()) ? undefined : at;
}

const UNITS = [
  ["day", DAY],
  ["hour", HOUR],
  ["minute", 60],
  ["second", 1],
] as const;

/** A duration in whole units that add up to it, such as "8 hours" or "1 hour 30 minutes". Up to two days it is in hours, as "24 hours" is among the durations offered. */
export function formatDuration(seconds: number): string {
  const parts: string[] = [];
  let rest = seconds;
  for (const [unit, size] of UNITS) {
    const count = unit === "day" && rest < 2 * DAY ? 0 : Math.floor(rest / size);
    if (count === 0) continue;
    rest -= count * size;
    parts.push(new Intl.NumberFormat("en", { style: "unit", unit, unitDisplay: "long" }).format(count));
  }
  return parts.join(" ");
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
