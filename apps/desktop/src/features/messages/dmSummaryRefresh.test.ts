import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { CATCH_UP_DELAY_MS, CatchUpQueue } from "./catchUpQueue";
import { SummaryCatchUp, SummaryFreshness } from "./dmSummaryRefresh";

/** Reads a summary the way `load` does: begin, then finish when the page is answered. */
function readNow(freshness: SummaryFreshness, peer: string) {
  freshness.finish(peer, freshness.begin());
}

describe("SummaryFreshness", () => {
  it("counts every ready summary stale after a full notice, which names no conversation", () => {
    const freshness = new SummaryFreshness();
    for (const peer of ["a", "b", "c"]) readNow(freshness, peer);
    expect(["a", "b", "c"].every((peer) => freshness.isCurrent(peer))).toBe(true);

    freshness.markAll();

    expect(["a", "b", "c"].some((peer) => freshness.isCurrent(peer))).toBe(false);
    readNow(freshness, "b");
    expect(freshness.isCurrent("b")).toBe(true);
    expect(freshness.isCurrent("a")).toBe(false);
    expect(freshness.isCurrent("c")).toBe(false);
  });

  it("does not count a summary copied in without a read as current after a full notice", () => {
    const freshness = new SummaryFreshness();
    expect(freshness.isCurrent("copied")).toBe(true);
    freshness.markAll();
    expect(freshness.isCurrent("copied")).toBe(false);
  });

  it("does not count a read begun before a full notice, even when it is answered after", () => {
    const freshness = new SummaryFreshness();
    const startedBefore = freshness.begin();
    freshness.markAll();
    freshness.finish("a", startedBefore);
    expect(freshness.isCurrent("a")).toBe(false);

    freshness.finish("a", freshness.begin());
    expect(freshness.isCurrent("a")).toBe(true);
  });

  it("still marks one conversation after a full notice, and leaves the others current", () => {
    const freshness = new SummaryFreshness();
    freshness.markAll();
    for (const peer of ["a", "b"]) readNow(freshness, peer);
    expect(freshness.isCurrent("a")).toBe(true);
    expect(freshness.isCurrent("b")).toBe(true);

    freshness.mark("a");

    expect(freshness.isCurrent("a")).toBe(false);
    expect(freshness.isCurrent("b")).toBe(true);
    readNow(freshness, "a");
    expect(freshness.isCurrent("a")).toBe(true);
  });

  it("keeps a conversation stale when a notice for it came while its read ran", () => {
    const freshness = new SummaryFreshness();
    const startedAt = freshness.begin();
    freshness.mark("a");
    freshness.finish("a", startedAt);
    expect(freshness.isCurrent("a")).toBe(false);
  });

  it("forgets an evicted summary and starts over on reset", () => {
    const freshness = new SummaryFreshness();
    freshness.markAll();
    readNow(freshness, "a");
    freshness.mark("a");
    freshness.forget("a");
    expect(freshness.isCurrent("a")).toBe(false);

    freshness.reset();
    expect(freshness.isCurrent("a")).toBe(true);
    expect(freshness.begin()).toBe(0);
  });
});

describe("SummaryCatchUp", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  const CACHED = Array.from({ length: 300 }, (_, index) => `peer-${index}`);
  const VISIBLE = ["peer-4", "peer-9"];

  /** Every cached summary read once, then a full notice of `cause`; reads are counted. */
  function setup() {
    const freshness = new SummaryFreshness();
    for (const peer of CACHED) readNow(freshness, peer);
    const reads: string[] = [];
    const queue = new CatchUpQueue(
      async (peer) => {
        reads.push(peer);
        readNow(freshness, peer);
      },
      (peer) => (VISIBLE.includes(peer) ? 1 : 0),
    );
    queue.setOpen(true);
    const catchUp = new SummaryCatchUp(freshness, queue, () => CACHED, () => VISIBLE);
    return { freshness, reads, catchUp };
  }

  it("reads only the rows a screen asked for after a command, and keeps the rest current", async () => {
    const { freshness, reads, catchUp } = setup();
    catchUp.full("command");
    await vi.advanceTimersByTimeAsync(CATCH_UP_DELAY_MS * 2);
    expect(reads.sort()).toEqual([...VISIBLE].sort());
    expect(CACHED.every((peer) => freshness.isCurrent(peer))).toBe(true);
  });

  it("marks every summary at once after an overflow or a lag, and reads them when the run is over", async () => {
    for (const cause of ["overflow", "lag"] as const) {
      const { freshness, reads, catchUp } = setup();
      catchUp.full(cause);
      expect(CACHED.some((peer) => freshness.isCurrent(peer))).toBe(false);
      expect(reads).toEqual([]);
      await vi.advanceTimersByTimeAsync(CATCH_UP_DELAY_MS);
      expect(reads).toHaveLength(CACHED.length);
      expect(reads.slice(0, 2).sort()).toEqual([...VISIBLE].sort());
      expect(CACHED.every((peer) => freshness.isCurrent(peer))).toBe(true);
    }
  });

  it("reads everything once for a run of full notices", async () => {
    const { reads, catchUp } = setup();
    for (let step = 0; step < 5; step++) {
      catchUp.full(step % 2 === 0 ? "lag" : "overflow");
      await vi.advanceTimersByTimeAsync(CATCH_UP_DELAY_MS / 10);
    }
    await vi.advanceTimersByTimeAsync(CATCH_UP_DELAY_MS * 2);
    expect(reads).toHaveLength(CACHED.length);
  });

  it("treats a full notice with no stated cause as one that may hide news", async () => {
    const { reads, catchUp } = setup();
    catchUp.full(null);
    await vi.advanceTimersByTimeAsync(CATCH_UP_DELAY_MS);
    expect(reads).toHaveLength(CACHED.length);
  });

  it("drops the catch-up that waits when cancelled, but the summaries stay marked", async () => {
    const { freshness, reads, catchUp } = setup();
    catchUp.full("lag");
    catchUp.cancel();
    await vi.advanceTimersByTimeAsync(CATCH_UP_DELAY_MS * 2);
    expect(reads).toEqual([]);
    expect(freshness.isCurrent("peer-7")).toBe(false);
  });
});
