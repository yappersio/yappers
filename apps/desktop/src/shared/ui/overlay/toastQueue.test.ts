import { describe, expect, it } from "vitest";

import {
  EMPTY_DECK,
  MAX_VISIBLE_TOASTS,
  deckTransform,
  dismissToast,
  expireToasts,
  nextExpiry,
  pauseToasts,
  removeToast,
  resumeToasts,
  showToast,
  toastDuration,
  updateToast,
  visibleToasts,
} from "./toastQueue";

describe("toast timing", () => {
  it("scales info and positive with length, capped at 9 s", () => {
    expect(toastDuration({ tone: "info", title: "Saved" })).toBe(4_000 + 50 * 5);
    expect(toastDuration({ tone: "positive", title: "x".repeat(200) })).toBe(9_000);
  });

  it("gives warnings 8 s and keeps danger and progress until resolved", () => {
    expect(toastDuration({ tone: "warning", title: "Storage limited" })).toBe(8_000);
    expect(toastDuration({ tone: "danger", title: "Send failed" })).toBe("persistent");
    expect(toastDuration({ tone: "progress", title: "Uploading" })).toBe("persistent");
  });

  it("keeps a toast with an action at least 8 s and honours an explicit duration", () => {
    const action = { label: "Undo", onAction: () => undefined };
    expect(toastDuration({ tone: "info", title: "Moved", action })).toBe(8_000);
    expect(toastDuration({ tone: "danger", title: "x", duration: 2_000 })).toBe(2_000);
  });
});

describe("toast deck", () => {
  it("dedupes by key: updates in place, restarts the timer, counts up", () => {
    const first = showToast(EMPTY_DECK, "t1", { tone: "info", title: "Copied", dedupeKey: "copy" }, 0);
    const second = showToast(first.state, "t2", { tone: "info", title: "Copied", dedupeKey: "copy" }, 1_000);
    expect(second.id).toBe("t1");
    expect(second.state.toasts).toHaveLength(1);
    expect(second.state.toasts[0]!.count).toBe(2);
    expect(second.state.toasts[0]!.runningSince).toBe(1_000);
  });

  it("expires on time, pauses keeping the rest, resumes", () => {
    let state = showToast(EMPTY_DECK, "t1", { tone: "warning", title: "Offline" }, 0).state;
    expect(nextExpiry(state)).toBe(8_000);
    state = pauseToasts(state, 3_000);
    expect(nextExpiry(state)).toBeNull();
    state = resumeToasts(state, 10_000);
    expect(nextExpiry(state)).toBe(15_000);
    const early = expireToasts(state, 14_999);
    expect(early.expired).toHaveLength(0);
    const due = expireToasts(state, 15_000);
    expect(due.expired.map((toast) => toast.id)).toEqual(["t1"]);
    expect(due.state.toasts[0]!.closing).toBe(true);
    expect(removeToast(due.state, "t1").toasts).toHaveLength(0);
  });

  it("starts paused toasts paused", () => {
    const paused = pauseToasts(EMPTY_DECK, 0);
    const state = showToast(paused, "t1", { tone: "info", title: "Hi" }, 0).state;
    expect(state.toasts[0]!.runningSince).toBeNull();
    expect(nextExpiry(state)).toBeNull();
  });

  it("retimes on a new tone and ignores leaving toasts", () => {
    let state = showToast(EMPTY_DECK, "t1", { tone: "progress", title: "Sending" }, 0).state;
    expect(nextExpiry(state)).toBeNull();
    state = updateToast(state, "t1", { tone: "positive", title: "Sent" }, 500);
    expect(nextExpiry(state)).toBe(500 + 4_000 + 50 * 4);
    state = dismissToast(state, "t1");
    const unchanged = updateToast(state, "t1", { title: "Again" }, 600);
    expect(unchanged.toasts[0]!.options.title).toBe("Sent");
  });

  it("shows at most three, newest first, plus the ones leaving", () => {
    let state = EMPTY_DECK;
    for (let index = 1; index <= 5; index += 1) {
      state = showToast(state, `t${index}`, { tone: "danger", title: `Error ${index}` }, index).state;
    }
    expect(visibleToasts(state).map((toast) => toast.id)).toEqual(["t5", "t4", "t3"]);
    expect(MAX_VISIBLE_TOASTS).toBe(3);
    state = dismissToast(state, "t5");
    expect(visibleToasts(state).map((toast) => toast.id)).toEqual(["t5", "t4", "t3", "t2"]);
  });

  it("stacks the collapsed deck and stands the expanded one on measured heights", () => {
    expect(deckTransform(0, false, [])).toEqual({ y: -0, scale: 1 });
    expect(deckTransform(2, false, [])).toEqual({ y: -16, scale: 0.92 });
    expect(deckTransform(2, true, [60, 80, 50])).toEqual({ y: -(60 + 8 + 80 + 8), scale: 1 });
  });
});
