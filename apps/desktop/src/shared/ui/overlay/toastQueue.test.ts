import { describe, expect, it } from "vitest";

import {
  EMPTY_DECK,
  MAX_VISIBLE_TOASTS,
  deckTransform,
  dismissToast,
  expireToasts,
  nextExpiry,
  hoverToast,
  removeToast,
  showToast,
  toastDuration,
  updateToast,
  visibleToasts,
} from "./toastQueue";

describe("toast timing", () => {
  it("closes every toast after two seconds, whatever its tone, length or action", () => {
    const action = { label: "Undo", onAction: () => undefined };
    expect(toastDuration({ tone: "info", title: "Saved" })).toBe(2_000);
    expect(toastDuration({ tone: "positive", title: "x".repeat(200) })).toBe(2_000);
    expect(toastDuration({ tone: "warning", title: "Storage limited" })).toBe(2_000);
    expect(toastDuration({ tone: "danger", title: "Send failed" })).toBe(2_000);
    expect(toastDuration({ tone: "info", title: "Moved", action })).toBe(2_000);
  });

  it("keeps a progress toast until its work settles and honours an explicit duration", () => {
    expect(toastDuration({ tone: "progress", title: "Uploading" })).toBe("persistent");
    expect(toastDuration({ tone: "danger", title: "x", duration: "persistent" })).toBe("persistent");
    expect(toastDuration({ tone: "info", title: "x", duration: 500 })).toBe(500);
  });
});

describe("toast deck", () => {
  it("collapses identical toasts into one: same words, one timer restarted, counted", () => {
    const first = showToast(EMPTY_DECK, "t1", { tone: "info", title: "Close pane", description: "Undo" }, 0);
    const second = showToast(first.state, "t2", { tone: "info", title: "Close pane", description: "Undo" }, 1_000);
    expect(second.id).toBe("t1");
    expect(second.state.toasts).toHaveLength(1);
    expect(second.state.toasts[0]!.count).toBe(2);
    expect(second.state.toasts[0]!.runningSince).toBe(1_000);
    const other = showToast(second.state, "t3", { tone: "info", title: "Close pane", description: "Other" }, 1_500);
    expect(other.state.toasts).toHaveLength(2);
  });

  it("collapses by dedupe key too, and keeps progress toasts apart", () => {
    const first = showToast(EMPTY_DECK, "t1", { tone: "info", title: "A", dedupeKey: "k" }, 0);
    const second = showToast(first.state, "t2", { tone: "info", title: "B", dedupeKey: "k" }, 10);
    expect(second.state.toasts).toHaveLength(1);
    expect(second.state.toasts[0]!.options.title).toBe("B");
    let state = showToast(EMPTY_DECK, "p1", { tone: "progress", title: "Sending" }, 0).state;
    state = showToast(state, "p2", { tone: "progress", title: "Sending" }, 1).state;
    expect(state.toasts).toHaveLength(2);
  });

  it("expires on time and pauses only while the pointer is over that toast", () => {
    let state = showToast(EMPTY_DECK, "t1", { tone: "warning", title: "Offline" }, 0).state;
    state = showToast(state, "t2", { tone: "info", title: "Other" }, 0).state;
    expect(nextExpiry(state)).toBe(2_000);
    state = hoverToast(state, "t1", true, 500);
    expect(state.toasts[0]!.runningSince).toBeNull();
    expect(state.toasts[1]!.runningSince).toBe(0);
    const other = expireToasts(state, 2_000);
    expect(other.expired.map((toast) => toast.id)).toEqual(["t2"]);
    state = hoverToast(other.state, "t1", false, 10_000);
    expect(nextExpiry(state)).toBe(11_500);
    expect(expireToasts(state, 11_499).expired).toHaveLength(0);
    const due = expireToasts(state, 11_500);
    expect(due.expired.map((toast) => toast.id)).toEqual(["t1"]);
    expect(removeToast(due.state, "t1").toasts.map((toast) => toast.id)).toEqual(["t2"]);
  });

  it("restarts a hovered toast's timer paused when an identical one arrives", () => {
    let state = showToast(EMPTY_DECK, "t1", { tone: "info", title: "Copied" }, 0).state;
    state = hoverToast(state, "t1", true, 100);
    state = showToast(state, "t2", { tone: "info", title: "Copied" }, 200).state;
    expect(state.toasts[0]!.remaining).toBe(2_000);
    expect(nextExpiry(state)).toBeNull();
  });

  it("retimes on a new tone and ignores leaving toasts", () => {
    let state = showToast(EMPTY_DECK, "t1", { tone: "progress", title: "Sending" }, 0).state;
    expect(nextExpiry(state)).toBeNull();
    state = updateToast(state, "t1", { tone: "positive", title: "Sent" }, 500);
    expect(nextExpiry(state)).toBe(500 + 2_000);
    state = dismissToast(state, "t1");
    const unchanged = updateToast(state, "t1", { title: "Again" }, 600);
    expect(unchanged.toasts[0]!.options.title).toBe("Sent");
  });

  it("keeps the timer when an update repeats the tone", () => {
    let state = showToast(EMPTY_DECK, "t1", { tone: "info", title: "Same" }, 0).state;
    state = updateToast(state, "t1", { tone: "info", title: "Same" }, 1_500);
    expect(nextExpiry(state)).toBe(2_000);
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
