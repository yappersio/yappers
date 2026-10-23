import { describe, expect, it } from "vitest";

import { INITIAL_LOGO_MOTION, logoMotion } from "./logoMotionModel";

describe("logo visual ownership and state arbitration", () => {
  it("settles typing only at a complete iteration", () => {
    const typing = logoMotion(INITIAL_LOGO_MOTION, { kind: "input" });
    const quiet = logoMotion(typing, { kind: "settle" });
    expect(quiet.typing).toBe(true);
    expect(quiet.settling).toBe(true);
    expect(logoMotion(quiet, { kind: "iteration" }).typing).toBe(false);
  });

  it("a key press while already typing keeps the same state, so nothing renders again", () => {
    const typing = logoMotion(INITIAL_LOGO_MOTION, { kind: "input" });
    expect(logoMotion(typing, { kind: "input" })).toBe(typing);
    expect(logoMotion(INITIAL_LOGO_MOTION, { kind: "settle" })).toBe(INITIAL_LOGO_MOTION);
  });

  it("a new key cancels an earlier settle boundary", () => {
    const quiet = logoMotion(logoMotion(INITIAL_LOGO_MOTION, { kind: "input" }), { kind: "settle" });
    const resumed = logoMotion(quiet, { kind: "input" });
    expect(logoMotion(resumed, { kind: "iteration" }).typing).toBe(true);
    expect(resumed.settling).toBe(false);
  });

  it("a restarted notification rejects completion from the older hop", () => {
    const first = logoMotion(INITIAL_LOGO_MOTION, { kind: "notify" });
    const second = logoMotion(first, { kind: "notify" });
    expect(second.notifyEpoch).toBeGreaterThan(first.notifyEpoch);
    expect(logoMotion(second, { kind: "notify-finished", epoch: first.notifyEpoch }).notifying).toBe(true);
    expect(logoMotion(second, { kind: "notify-finished", epoch: second.notifyEpoch }).notifying).toBe(false);
  });

  it("news received while hidden creates no deferred hop", () => {
    const hidden = logoMotion(INITIAL_LOGO_MOTION, { kind: "hidden", value: true });
    const ignored = logoMotion(hidden, { kind: "notify" });
    const visible = logoMotion(ignored, { kind: "hidden", value: false });
    expect(visible.notifying).toBe(false);
    expect(visible.notifyEpoch).toBe(INITIAL_LOGO_MOTION.notifyEpoch);
  });

  it("hiding an existing hop preserves its pauseable epoch", () => {
    const first = logoMotion(INITIAL_LOGO_MOTION, { kind: "notify" });
    const hidden = logoMotion(first, { kind: "hidden", value: true });
    expect(hidden.notifying).toBe(true);
    expect(hidden.notifyEpoch).toBe(first.notifyEpoch);
    expect(logoMotion(hidden, { kind: "notify" })).toBe(hidden);
  });

  it("reduction retires current motion and suppresses a new notification", () => {
    const active = logoMotion(logoMotion(INITIAL_LOGO_MOTION, { kind: "input" }), { kind: "notify" });
    const reduced = logoMotion(active, { kind: "reduced", value: true });
    expect(reduced.typing).toBe(false);
    expect(reduced.notifying).toBe(false);
    expect(logoMotion(reduced, { kind: "notify" })).toBe(reduced);
  });

  it("owner reset invalidates old completion without losing environment state", () => {
    const active = logoMotion(INITIAL_LOGO_MOTION, { kind: "notify" });
    const hidden = logoMotion(active, { kind: "hidden", value: true });
    const next = logoMotion(hidden, { kind: "reset" });
    expect(next.hidden).toBe(true);
    expect(next.notifyEpoch).toBeGreaterThan(active.notifyEpoch);
    expect(next.notifying).toBe(false);
    expect(next.typing).toBe(false);
    expect(logoMotion(next, { kind: "notify-finished", epoch: active.notifyEpoch }).notifyEpoch).toBe(next.notifyEpoch);
  });
});
