import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { createVoteDebounce } from "./voteDebounce";

describe("poll vote debounce", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("sends only the newest ballot once the delay passes", () => {
    const sent: number[] = [];
    const debounce = createVoteDebounce((choices) => sent.push(choices), 2_000);
    debounce.schedule(0b01);
    debounce.schedule(0b11);
    vi.advanceTimersByTime(1_999);
    expect(sent).toEqual([]);
    vi.advanceTimersByTime(1);
    expect(sent).toEqual([0b11]);
  });

  // M12 (opus-branch-polls): a card that unmounts inside the delay still
  // sends the ballot the reader picked.
  it("sends the pending ballot when the card goes away inside the delay", () => {
    const sent: number[] = [];
    const debounce = createVoteDebounce((choices) => sent.push(choices), 2_000);
    debounce.schedule(0b101);
    debounce.dispose();
    expect(sent).toEqual([0b101]);
    vi.advanceTimersByTime(5_000);
    expect(sent).toEqual([0b101]);
    debounce.schedule(0b1);
    debounce.flush();
    expect(sent).toEqual([0b101]);
  });

  it("sends nothing on dispose when no ballot is pending", () => {
    const sent: number[] = [];
    const debounce = createVoteDebounce((choices) => sent.push(choices), 2_000);
    debounce.schedule(0b1);
    debounce.flush();
    debounce.dispose();
    expect(sent).toEqual([0b1]);
  });
});
