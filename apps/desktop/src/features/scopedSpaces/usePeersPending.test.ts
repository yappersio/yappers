import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { createDelayedFlag, PEERS_PENDING_DELAY_MS } from "./usePeersPending";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

describe("the Waiting for peers note's debounce", () => {
  it("waits five seconds", () => {
    expect(PEERS_PENDING_DELAY_MS).toBe(5_000);
  });

  it("shows only after the condition held for the whole delay", () => {
    const onChange = vi.fn();
    const flag = createDelayedFlag(PEERS_PENDING_DELAY_MS, onChange);
    flag.set(true);
    vi.advanceTimersByTime(PEERS_PENDING_DELAY_MS - 1);
    expect(onChange).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(onChange.mock.calls).toEqual([[true]]);
    // Nothing repeats while it holds.
    flag.set(true);
    vi.advanceTimersByTime(60_000);
    expect(onChange).toHaveBeenCalledTimes(1);
  });

  it("hides at once when the condition ends", () => {
    const onChange = vi.fn();
    const flag = createDelayedFlag(PEERS_PENDING_DELAY_MS, onChange);
    flag.set(true);
    vi.advanceTimersByTime(PEERS_PENDING_DELAY_MS);
    flag.set(false);
    expect(onChange.mock.calls).toEqual([[true], [false]]);
    // Ending it again says nothing.
    flag.set(false);
    expect(onChange).toHaveBeenCalledTimes(2);
  });

  it("never shows a condition that flickers back inside the delay", () => {
    const onChange = vi.fn();
    const flag = createDelayedFlag(PEERS_PENDING_DELAY_MS, onChange);
    flag.set(true);
    vi.advanceTimersByTime(3_000);
    flag.set(false);
    vi.advanceTimersByTime(1_000);
    flag.set(true);
    // Three seconds into the second stretch: the first one does not count.
    vi.advanceTimersByTime(3_000);
    expect(onChange).not.toHaveBeenCalled();
    vi.advanceTimersByTime(2_000);
    expect(onChange.mock.calls).toEqual([[true]]);
  });

  it("keeps the first start when the condition is reported again", () => {
    const onChange = vi.fn();
    const flag = createDelayedFlag(PEERS_PENDING_DELAY_MS, onChange);
    flag.set(true);
    vi.advanceTimersByTime(3_000);
    flag.set(true);
    vi.advanceTimersByTime(2_000);
    expect(onChange.mock.calls).toEqual([[true]]);
  });

  it("says nothing after it is disposed", () => {
    const onChange = vi.fn();
    const flag = createDelayedFlag(PEERS_PENDING_DELAY_MS, onChange);
    flag.set(true);
    vi.advanceTimersByTime(1_000);
    flag.dispose();
    vi.advanceTimersByTime(PEERS_PENDING_DELAY_MS * 2);
    expect(onChange).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
    // A disposed flag started again (a remounted effect) runs a whole delay from there.
    flag.set(true);
    vi.advanceTimersByTime(PEERS_PENDING_DELAY_MS);
    expect(onChange.mock.calls).toEqual([[true]]);
  });
});
