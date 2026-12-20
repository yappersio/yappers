import { describe, expect, it } from "vitest";

import {
  ANSWERED_GRACE_MS,
  createFreezeWatchdog,
  FREEZE_STEP_MS,
  SILENT_FREEZE_MS,
  SPENT_STEP_MS,
  UNDRAWN_FREEZE_MS,
  type FreezeHost,
} from "./freezeWatchdog";

const PLACED: FreezeHost = { placed: true, gone: false, mayRewatch: true };

/** The frame captured at `ms`; a frame's time grows with each one. */
const frame = (ms: number, keyframe = false) => ({ keyframe, timestampUs: ms * 1_000 });

describe("looking at a watch", () => {
  it("is fine while pictures follow the frames", () => {
    const watchdog = createFreezeWatchdog(0);
    for (let now = 0; now < 10_000; now += 100) {
      watchdog.received(frame(now), now);
      expect(watchdog.look(now + 50)).toBe("fine");
      expect(watchdog.drew(now * 1_000, now + 60)).toBeNull();
    }
  });

  it("tells frames that draw nothing from no frames at all", () => {
    const watchdog = createFreezeWatchdog(0);
    expect(watchdog.look(SILENT_FREEZE_MS - 1)).toBe("fine");
    expect(watchdog.look(SILENT_FREEZE_MS)).toBe("silent");
    watchdog.received(frame(1), SILENT_FREEZE_MS);
    expect(watchdog.look(SILENT_FREEZE_MS + UNDRAWN_FREEZE_MS - 1)).toBe("fine");
    watchdog.received(frame(2), SILENT_FREEZE_MS + UNDRAWN_FREEZE_MS - 1);
    expect(watchdog.look(SILENT_FREEZE_MS + UNDRAWN_FREEZE_MS)).toBe("undrawn");
  });

  it("takes a still screen's one frame a second, reported half a second late, as fine", () => {
    const watchdog = createFreezeWatchdog(0);
    for (let now = 0; now < 20_000; now += 1_000) {
      watchdog.received(frame(now), now);
      expect(watchdog.look(now + 500)).toBe("fine");
      watchdog.drew(now * 1_000, now + 500);
      expect(watchdog.look(now + 999)).toBe("fine");
    }
  });
});

describe("which frame was drawn", () => {
  it("does not take an older picture drawn late for the newest frame", () => {
    const watchdog = createFreezeWatchdog(0);
    watchdog.received(frame(10), 10);
    watchdog.received(frame(370), 370);
    // The half-second report names the first frame; the second one never draws.
    watchdog.drew(10_000, 500);
    expect(watchdog.look(500 + UNDRAWN_FREEZE_MS - 1)).toBe("fine");
    expect(watchdog.look(500 + UNDRAWN_FREEZE_MS)).toBe("undrawn");
  });

  it("takes a picture that moves on late for no freeze", () => {
    const watchdog = createFreezeWatchdog(0);
    // Two seconds behind, but moving.
    for (let now = 0; now < 20_000; now += 100) {
      watchdog.received(frame(now), now);
      if (now >= 2_000 && now % 500 === 0) watchdog.drew((now - 2_000) * 1_000, now);
      if (now >= 2_500) expect(watchdog.look(now)).toBe("fine");
    }
  });

  it("learns that a decoder shows its newest frame only with the next one", () => {
    const watchdog = createFreezeWatchdog(0);
    watchdog.received(frame(0), 0);
    watchdog.received(frame(100), 100);
    watchdog.drew(0, 500);
    // The screen stands still: the last frame waits in the decoder. One keyframe pushes it out, and
    // waits there itself.
    expect(watchdog.look(2_000)).toBe("undrawn");
    expect(watchdog.step(2_000, PLACED)).toBe("keyframe");
    watchdog.received(frame(2_200, true), 2_200);
    expect(watchdog.drew(100_000, 2_500)).toBe(2_000);
    for (let now = 3_000; now < 60_000; now += 500) {
      expect(watchdog.look(now)).not.toBe("undrawn");
      if (watchdog.look(now) === "silent") watchdog.rest(now);
    }
    // It still tells a decoder that stops: two frames, neither of them drawn.
    watchdog.received(frame(60_000), 60_000);
    watchdog.received(frame(60_100), 60_100);
    expect(watchdog.look(60_100 + UNDRAWN_FREEZE_MS)).toBe("undrawn");
  });

  it("keeps a bounded number of undrawn frames and the age of the first", () => {
    const watchdog = createFreezeWatchdog(0);
    for (let now = 0; now < 60_000; now += 16) watchdog.received(frame(now), now);
    expect(watchdog.look(60_000)).toBe("undrawn");
    watchdog.drew(60_000_000, 60_100);
    expect(watchdog.look(60_200)).toBe("fine");
  });
});

describe("bringing a frozen picture back", () => {
  it("asks for a keyframe, then another, then makes the watch again", () => {
    const watchdog = createFreezeWatchdog(0);
    const steps: Array<[number, string]> = [];
    for (let now = SILENT_FREEZE_MS; now <= 10_000; now += 500) {
      const step = watchdog.step(now, PLACED);
      if (step !== "wait") steps.push([now, step]);
      if (step === "rewatch") break;
    }
    expect(steps).toEqual([
      [2_000, "keyframe"],
      [2_000 + FREEZE_STEP_MS, "keyframe"],
      [2_000 + 2 * FREEZE_STEP_MS, "rewatch"],
    ]);
  });

  it("makes the watch again at once when the keyframe came and drew nothing", () => {
    const watchdog = createFreezeWatchdog(0);
    watchdog.received(frame(0), 0);
    expect(watchdog.step(1_500, PLACED)).toBe("keyframe");
    watchdog.received(frame(1_700, true), 1_700);
    expect(watchdog.step(1_700 + ANSWERED_GRACE_MS - 1, PLACED)).toBe("wait");
    expect(watchdog.step(1_700 + ANSWERED_GRACE_MS, PLACED)).toBe("rewatch");
  });

  it("leaves a watch the host still places or repairs to the host", () => {
    const watchdog = createFreezeWatchdog(0);
    const unplaced = { ...PLACED, placed: false };
    const steps = [];
    for (let now = 2_000; now <= 30_000; now += 500) steps.push(watchdog.step(now, unplaced));
    expect(steps).not.toContain("rewatch");
    expect(steps.filter((step) => step === "keyframe").length).toBeLessThanOrEqual(5);
  });

  it("makes a watch the host forgot again at once", () => {
    const watchdog = createFreezeWatchdog(0);
    expect(watchdog.step(2_000, { placed: false, gone: true, mayRewatch: true })).toBe("rewatch");
    expect(watchdog.step(2_500, { placed: false, gone: true, mayRewatch: false })).toBe("wait");
  });

  it("goes on slowly once no new watch may be made", () => {
    const watchdog = createFreezeWatchdog(0);
    const spent = { ...PLACED, mayRewatch: false };
    const asked: number[] = [];
    for (let now = 2_000; now <= 62_000; now += 500) {
      const step = watchdog.step(now, spent);
      expect(step).not.toBe("rewatch");
      if (step === "keyframe") asked.push(now);
    }
    expect(asked.slice(0, 4)).toEqual([2_000, 4_000, 4_000 + SPENT_STEP_MS,
      4_000 + 2 * SPENT_STEP_MS]);
  });

  it("starts over after the picture moved", () => {
    const watchdog = createFreezeWatchdog(0);
    watchdog.step(2_000, PLACED);
    watchdog.step(4_000, PLACED);
    expect(watchdog.frozen()).toBe(true);
    expect(watchdog.drew(1, 4_500)).toBe(4_500);
    expect(watchdog.frozen()).toBe(false);
    expect(watchdog.step(6_500, PLACED)).toBe("keyframe");
    expect(watchdog.step(8_500, PLACED)).toBe("keyframe");
  });
});

describe("the frozen time", () => {
  it("runs from the last picture, across windows, each freeze counted once", () => {
    const watchdog = createFreezeWatchdog(1_000);
    expect(watchdog.take(2_500)).toEqual({ frozenMs: 0, frozenCount: 0 });
    watchdog.step(3_000, PLACED);
    expect(watchdog.take(4_000)).toEqual({ frozenMs: 3_000, frozenCount: 1 });
    watchdog.drew(1, 4_600);
    expect(watchdog.take(10_000)).toEqual({ frozenMs: 600, frozenCount: 0 });
    expect(watchdog.take(20_000)).toEqual({ frozenMs: 0, frozenCount: 0 });
  });

  it("is none while the screen stands still or the stage is hidden", () => {
    const watchdog = createFreezeWatchdog(0);
    for (let now = 2_000; now < 60_000; now += 2_000) {
      expect(watchdog.look(now)).toBe("silent");
      watchdog.rest(now);
    }
    expect(watchdog.take(60_000)).toEqual({ frozenMs: 0, frozenCount: 0 });
  });
});
