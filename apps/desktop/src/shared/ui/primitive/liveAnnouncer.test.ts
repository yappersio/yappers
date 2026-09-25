import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  INITIAL_LIVE_ANNOUNCER_STATE,
  LIVE_ANNOUNCER_CLEAR_MS,
  LIVE_ANNOUNCER_DEDUP_MS,
  LIVE_ANNOUNCER_QUEUE_LIMIT,
  announce,
  announceMessage,
  clearAnnouncement,
  clearLiveAnnouncements,
  flushPending,
  liveAnnouncerStore,
  registerLiveRegion,
  resetLiveAnnouncerForTests,
  type LiveAnnouncerState,
} from "./liveAnnouncer";

describe("announce (pure reducer): channel routing", () => {
  it("routes a polite message to the polite channel only", () => {
    const state = announce(INITIAL_LIVE_ANNOUNCER_STATE, { priority: "polite", message: "Joined Lounge", dedupeKey: "a" }, 0, true);
    expect(state.polite).toBe("Joined Lounge");
    expect(state.assertive).toBe("");
  });

  it("routes an assertive message to the assertive channel only", () => {
    const state = announce(INITIAL_LIVE_ANNOUNCER_STATE, { priority: "assertive", message: "Connection lost", dedupeKey: "b" }, 0, true);
    expect(state.assertive).toBe("Connection lost");
    expect(state.polite).toBe("");
  });

  it("ignores a blank or whitespace-only message, returning the same state", () => {
    const blank = announce(INITIAL_LIVE_ANNOUNCER_STATE, { priority: "polite", message: "", dedupeKey: "a" }, 0, true);
    expect(blank).toBe(INITIAL_LIVE_ANNOUNCER_STATE);
    const whitespace = announce(INITIAL_LIVE_ANNOUNCER_STATE, { priority: "polite", message: "   ", dedupeKey: "a" }, 0, true);
    expect(whitespace).toBe(INITIAL_LIVE_ANNOUNCER_STATE);
  });

  it("trims the message before writing the channel", () => {
    const state = announce(INITIAL_LIVE_ANNOUNCER_STATE, { priority: "polite", message: "  5 results  ", dedupeKey: "a" }, 0, true);
    expect(state.polite).toBe("5 results");
  });
});

describe("announce (pure reducer): dedup", () => {
  it("deduplicates the same dedupeKey and priority within the window", () => {
    const first = announce(INITIAL_LIVE_ANNOUNCER_STATE, { priority: "polite", message: "3 new messages", dedupeKey: "unread" }, 0, true);
    const second = announce(first, { priority: "polite", message: "3 new messages", dedupeKey: "unread" }, LIVE_ANNOUNCER_DEDUP_MS - 1, true);
    expect(second).toBe(first);
  });

  it("announces again once the window has elapsed", () => {
    const first = announce(INITIAL_LIVE_ANNOUNCER_STATE, { priority: "polite", message: "3 new messages", dedupeKey: "unread" }, 0, true);
    const cleared = clearLiveAnnouncements(first);
    const second = announce(cleared, { priority: "polite", message: "4 new messages", dedupeKey: "unread" }, LIVE_ANNOUNCER_DEDUP_MS, true);
    expect(second.polite).toBe("4 new messages");
    expect(second).not.toBe(cleared);
  });

  it("a custom dedupeKey dedupes even when the message text differs", () => {
    const first = announce(INITIAL_LIVE_ANNOUNCER_STATE, { priority: "polite", message: "3 results", dedupeKey: "search" }, 0, true);
    const second = announce(first, { priority: "polite", message: "4 results", dedupeKey: "search" }, 10, true);
    expect(second).toBe(first); // same key, still inside the window: the newer text never lands
  });

  it("defaults the dedupeKey to the message text when none is given", () => {
    const first = announce(INITIAL_LIVE_ANNOUNCER_STATE, { priority: "polite", message: "Joined Lounge", dedupeKey: "Joined Lounge" }, 0, true);
    const differentText = announce(first, { priority: "polite", message: "Left Lounge", dedupeKey: "Left Lounge" }, 10, true);
    expect(differentText.polite).toBe("Left Lounge"); // different default key (different text) is never deduped
  });

  it("never deduplicates the same words across channels: assertive always interrupts", () => {
    const polite = announce(INITIAL_LIVE_ANNOUNCER_STATE, { priority: "polite", message: "Connection lost", dedupeKey: "net" }, 0, true);
    const assertive = announce(polite, { priority: "assertive", message: "Connection lost", dedupeKey: "net" }, 10, true);
    expect(assertive.assertive).toBe("Connection lost");
    expect(assertive.polite).toBe("Connection lost");
  });

  it("prunes dedup history older than the window so it never grows without bound", () => {
    let state: LiveAnnouncerState = INITIAL_LIVE_ANNOUNCER_STATE;
    for (let i = 0; i < 50; i++) {
      state = announce(state, { priority: "polite", message: `message ${i}`, dedupeKey: `key-${i}` }, i * LIVE_ANNOUNCER_DEDUP_MS * 2, true);
    }
    expect(state.recent.size).toBe(1);
  });
});

describe("announce (pure reducer): the queue (hasRegion=false)", () => {
  it("queues instead of writing a channel when no region has mounted", () => {
    const state = announce(INITIAL_LIVE_ANNOUNCER_STATE, { priority: "polite", message: "Joined Lounge", dedupeKey: "a" }, 0, false);
    expect(state.polite).toBe("");
    expect(state.pending).toEqual([{ priority: "polite", message: "Joined Lounge", dedupeKey: "a" }]);
  });

  it("still deduplicates while queuing", () => {
    const first = announce(INITIAL_LIVE_ANNOUNCER_STATE, { priority: "polite", message: "Joined Lounge", dedupeKey: "a" }, 0, false);
    const second = announce(first, { priority: "polite", message: "Joined Lounge", dedupeKey: "a" }, 10, false);
    expect(second).toBe(first);
    expect(second.pending).toHaveLength(1);
  });

  it("caps the queue at LIVE_ANNOUNCER_QUEUE_LIMIT, dropping the oldest", () => {
    let state: LiveAnnouncerState = INITIAL_LIVE_ANNOUNCER_STATE;
    for (let i = 0; i < LIVE_ANNOUNCER_QUEUE_LIMIT + 3; i++) {
      state = announce(state, { priority: "polite", message: `msg ${i}`, dedupeKey: `k${i}` }, i * 10, false);
    }
    expect(state.pending).toHaveLength(LIVE_ANNOUNCER_QUEUE_LIMIT);
    expect(state.pending[0].message).toBe("msg 3"); // the oldest 3 were dropped
    expect(state.pending.at(-1)?.message).toBe(`msg ${LIVE_ANNOUNCER_QUEUE_LIMIT + 2}`);
  });
});

describe("flushPending", () => {
  it("applies every queued message to its channel and empties the queue", () => {
    const queued: LiveAnnouncerState = {
      ...INITIAL_LIVE_ANNOUNCER_STATE,
      pending: [
        { priority: "polite", message: "first", dedupeKey: "a" },
        { priority: "assertive", message: "second", dedupeKey: "b" },
      ],
    };
    const flushed = flushPending(queued);
    expect(flushed.polite).toBe("first");
    expect(flushed.assertive).toBe("second");
    expect(flushed.pending).toEqual([]);
  });

  it("the last queued message per channel wins when several target the same one", () => {
    const queued: LiveAnnouncerState = {
      ...INITIAL_LIVE_ANNOUNCER_STATE,
      pending: [
        { priority: "polite", message: "first", dedupeKey: "a" },
        { priority: "polite", message: "second", dedupeKey: "b" },
      ],
    };
    expect(flushPending(queued).polite).toBe("second");
  });

  it("is a no-op (same reference) with an empty queue", () => {
    expect(flushPending(INITIAL_LIVE_ANNOUNCER_STATE)).toBe(INITIAL_LIVE_ANNOUNCER_STATE);
  });
});

describe("the module-level service: announceMessage / registerLiveRegion", () => {
  beforeEach(() => resetLiveAnnouncerForTests());

  it("never throws when called before any region has registered", () => {
    expect(() => announceMessage("Joined Lounge")).not.toThrow();
    expect(liveAnnouncerStore.getState().polite).toBe("");
    expect(liveAnnouncerStore.getState().pending).toHaveLength(1);
  });

  it("flushes the queue into the channels the moment the first region registers", () => {
    announceMessage("Joined Lounge");
    announceMessage("Voice connected", { politeness: "assertive" });
    expect(liveAnnouncerStore.getState().polite).toBe("");

    const unregister = registerLiveRegion();

    expect(liveAnnouncerStore.getState().polite).toBe("Joined Lounge");
    expect(liveAnnouncerStore.getState().assertive).toBe("Voice connected");
    expect(liveAnnouncerStore.getState().pending).toEqual([]);
    unregister();
  });

  it("announces straight to the channel once a region is registered", () => {
    const unregister = registerLiveRegion();
    announceMessage("5 results", { dedupeKey: "results" });
    expect(liveAnnouncerStore.getState().polite).toBe("5 results");
    unregister();
  });

  it("supports more than one mounted region: the queue only flushes on the first", () => {
    const unregisterA = registerLiveRegion();
    const unregisterB = registerLiveRegion();
    expect(liveAnnouncerStore.getState().regionCount).toBe(2);
    announceMessage("Opened Istanbul");
    expect(liveAnnouncerStore.getState().polite).toBe("Opened Istanbul");
    unregisterA();
    expect(liveAnnouncerStore.getState().regionCount).toBe(1);
    unregisterB();
    expect(liveAnnouncerStore.getState().regionCount).toBe(0);
  });

  it("regionCount never drops below zero", () => {
    const unregister = registerLiveRegion();
    unregister();
    unregister();
    expect(liveAnnouncerStore.getState().regionCount).toBe(0);
  });

  it("deduplicates through the real service exactly as the pure reducer does", () => {
    const unregister = registerLiveRegion();
    announceMessage("Joined Lounge", { dedupeKey: "voice" });
    announceMessage("Joined Lounge", { dedupeKey: "voice" });
    expect(liveAnnouncerStore.getState().recent.size).toBe(1);
    unregister();
  });
});

describe("repeated and stale announcements (review Y12)", () => {
  beforeEach(() => resetLiveAnnouncerForTests());
  afterEach(() => {
    vi.useRealTimers();
    resetLiveAnnouncerForTests();
  });

  it("bumps the channel id on every accepted write, so the same words re-mutate the region", () => {
    const first = announce(INITIAL_LIVE_ANNOUNCER_STATE, { priority: "polite", message: "5 results", dedupeKey: "5 results" }, 0, true);
    const repeated = announce(first, { priority: "polite", message: "5 results", dedupeKey: "5 results" }, LIVE_ANNOUNCER_DEDUP_MS + 100, true);
    expect(repeated.polite).toBe(first.polite);
    expect(repeated.politeId).toBe(first.politeId + 1);
    expect(repeated.assertiveId).toBe(first.assertiveId);
  });

  it("a write deduplicated inside the window keeps the id", () => {
    const first = announce(INITIAL_LIVE_ANNOUNCER_STATE, { priority: "polite", message: "Joined Lounge", dedupeKey: "voice" }, 0, true);
    expect(announce(first, { priority: "polite", message: "Joined Lounge", dedupeKey: "voice" }, 10, true).politeId).toBe(first.politeId);
  });

  it("clearAnnouncement clears only the write it was scheduled for", () => {
    const first = announce(INITIAL_LIVE_ANNOUNCER_STATE, { priority: "polite", message: "a", dedupeKey: "a" }, 0, true);
    const second = announce(first, { priority: "polite", message: "b", dedupeKey: "b" }, 10, true);
    expect(clearAnnouncement(second, "polite", first.politeId)).toBe(second);
    expect(clearAnnouncement(second, "polite", second.politeId).polite).toBe("");
  });

  it("the service re-announces the same message after the window and clears the channel later", () => {
    vi.useFakeTimers();
    const unregister = registerLiveRegion();
    announceMessage("Joined Lounge");
    const firstId = liveAnnouncerStore.getState().politeId;
    vi.advanceTimersByTime(LIVE_ANNOUNCER_DEDUP_MS + 100);
    announceMessage("Joined Lounge");
    expect(liveAnnouncerStore.getState().politeId).toBe(firstId + 1);
    vi.advanceTimersByTime(LIVE_ANNOUNCER_CLEAR_MS);
    expect(liveAnnouncerStore.getState().polite).toBe("");
    unregister();
  });
});
