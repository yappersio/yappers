import { describe, expect, it } from "vitest";

import {
  NEWEST_SETTLE_MS,
  NEWEST_WAIT_MS,
  createNewestArrivals,
  type NewestClock,
} from "./newestArrival";
import type { NoticeTarget } from "./noticeTarget";

/** A clock that only moves when a sleep runs, with the notes a test schedules on the way. */
function fakeClock(schedule: Map<number, () => void> = new Map()) {
  let now = 0;
  const clock: NewestClock = {
    now: () => now,
    async sleep(ms, wake) {
      let woken = false;
      wake(() => {
        woken = true;
      });
      const until = now + ms;
      for (const at of [...schedule.keys()].sort((a, b) => a - b)) {
        if (at > now && at <= until) {
          now = at;
          schedule.get(at)?.();
          schedule.delete(at);
          if (woken) return;
        }
      }
      now = until;
    },
  };
  return clock;
}

const alice: NoticeTarget = { kind: "direct", peerAccountId: "alice" };
const general: NoticeTarget = { kind: "channel", spaceId: "s1", channelId: "c1" };

describe("the newest conversation a push-hint tap opens (m12)", () => {
  it("opens the newest arrival once the fetch's notes settle", async () => {
    const schedule = new Map<number, () => void>();
    const clock = fakeClock(schedule);
    const arrivals = createNewestArrivals(clock);
    schedule.set(200, () => arrivals.note(alice, 5_000));
    schedule.set(400, () => arrivals.note(general, 9_000));
    schedule.set(600, () => arrivals.note(alice, 7_000));
    expect(await arrivals.settled()).toEqual(general);
    expect(clock.now()).toBe(600 + NEWEST_SETTLE_MS);
  });

  it("opens at once what a finished fetch already noted", async () => {
    const clock = fakeClock();
    const arrivals = createNewestArrivals(clock);
    arrivals.note(alice, 1);
    await clock.sleep(NEWEST_SETTLE_MS, () => undefined);
    expect(await arrivals.settled()).toEqual(alice);
  });

  it("stays where it is when nothing arrives in time, and forgets another run's notes", async () => {
    const clock = fakeClock();
    const arrivals = createNewestArrivals(clock);
    arrivals.note(alice, 1);
    arrivals.reset();
    expect(await arrivals.settled()).toBeNull();
    expect(clock.now()).toBe(NEWEST_WAIT_MS);
  });
});
