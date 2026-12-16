import { describe, expect, it } from "vitest";
import { expiryFor, formatRelative, toLocalInput, toWire } from "@/lib/time";

const now = new Date("2026-12-16T08:00:30.500Z");

describe("expiryFor", () => {
  it("adds a preset to the time", () => {
    expect(expiryFor("1h", "", now)?.toISOString()).toBe("2026-12-16T09:00:30.500Z");
    expect(expiryFor("24h", "", now)?.toISOString()).toBe("2026-12-17T08:00:30.500Z");
    expect(expiryFor("7d", "", now)?.toISOString()).toBe("2026-12-23T08:00:30.500Z");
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
