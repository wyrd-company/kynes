import { describe, expect, it } from "vitest";
import { DURATIONS, expiryFor, formatDuration, formatRelative, toLocalInput, toWire } from "@/lib/time";

const now = new Date("2026-12-16T08:00:30.500Z");

describe("expiryFor", () => {
  it("adds a duration to the time", () => {
    expect(expiryFor(3600, "", now)?.toISOString()).toBe("2026-12-16T09:00:30.500Z");
    expect(expiryFor(604_800, "", now)?.toISOString()).toBe("2026-12-23T08:00:30.500Z");
  });

  it("gives no expiry for none, and nothing yet for an empty date", () => {
    expect(expiryFor("none", "", now)).toBeNull();
    expect(expiryFor("date", "", now)).toBeUndefined();
  });

  it("reads a date as local time", () => {
    const at = expiryFor("date", "2026-12-20T17:30", now);
    expect(at && toLocalInput(at)).toBe("2026-12-20T17:30");
  });
});

describe("formatDuration", () => {
  it("names the durations on offer", () => {
    expect(DURATIONS.map(formatDuration)).toEqual(["1 hour", "8 hours", "24 hours", "7 days"]);
  });

  it("writes any other in units that add up to it", () => {
    expect(formatDuration(5400)).toBe("1 hour 30 minutes");
    expect(formatDuration(90)).toBe("1 minute 30 seconds");
    expect(formatDuration(1)).toBe("1 second");
    expect(formatDuration(36 * 3600)).toBe("36 hours");
    expect(formatDuration(48 * 3600)).toBe("2 days");
    expect(formatDuration(90_061 + 86_400)).toBe("2 days 1 hour 1 minute 1 second");
  });
});

describe("toWire", () => {
  it("writes RFC 3339 in UTC to the second", () => {
    expect(toWire(now)).toBe("2026-12-16T08:00:30Z");
  });
});

describe("formatRelative", () => {
  it("uses the largest whole unit", () => {
    expect(formatRelative("2026-12-17T08:00:30Z", now)).toBe("in 24 hours");
    expect(formatRelative("2026-12-18T08:00:31Z", now)).toBe("in 2 days");
    expect(formatRelative("2026-12-16T10:00:30Z", now)).toBe("in 2 hours");
    expect(formatRelative("2026-12-16T07:00:30Z", now)).toBe("1 hour ago");
  });
});
