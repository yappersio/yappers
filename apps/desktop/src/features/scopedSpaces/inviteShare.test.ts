import { describe, expect, it } from "vitest";

import { expiryTimerDelay, remainingTime } from "./inviteShare";

const NOW = 1_700_000_000_000;
const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

describe("remainingTime: how long a code still works, in the largest whole unit and never more", () => {
  it("counts whole days, rounded down, from a day up", () => {
    expect(remainingTime(NOW + 7 * DAY, NOW)).toEqual({ unit: "days", count: 7 });
    expect(remainingTime(NOW + 6 * DAY + 23 * HOUR, NOW)).toEqual({ unit: "days", count: 6 });
    expect(remainingTime(NOW + DAY, NOW)).toEqual({ unit: "days", count: 1 });
  });

  it("counts whole hours under a day", () => {
    expect(remainingTime(NOW + DAY - 1, NOW)).toEqual({ unit: "hours", count: 23 });
    expect(remainingTime(NOW + 5 * HOUR + 59 * MINUTE, NOW)).toEqual({ unit: "hours", count: 5 });
    expect(remainingTime(NOW + HOUR, NOW)).toEqual({ unit: "hours", count: 1 });
  });

  it("counts minutes under an hour, at least one while anything is left", () => {
    expect(remainingTime(NOW + HOUR - 1, NOW)).toEqual({ unit: "minutes", count: 59 });
    expect(remainingTime(NOW + 90_000, NOW)).toEqual({ unit: "minutes", count: 1 });
    expect(remainingTime(NOW + 1, NOW)).toEqual({ unit: "minutes", count: 1 });
  });

  it("is expired at the end and after it", () => {
    expect(remainingTime(NOW, NOW)).toEqual({ unit: "expired" });
    expect(remainingTime(NOW - DAY, NOW)).toEqual({ unit: "expired" });
  });
});

describe("expiryTimerDelay: when to look again", () => {
  it("waits until just after the end", () => {
    expect(expiryTimerDelay(NOW + 10_000, NOW)).toBe(10_050);
  });

  it("does not wait longer than a timer can", () => {
    expect(expiryTimerDelay(NOW + 100 * DAY, NOW)).toBe(2_147_483_647);
  });

  it("looks at once for a code that has ended", () => {
    expect(expiryTimerDelay(NOW - DAY, NOW)).toBe(50);
  });
});
