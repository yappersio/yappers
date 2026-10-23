import { describe, expect, it } from "vitest";

import { SUMMARY_READS, SummaryFreshness, SummaryReadQueue } from "./dmSummaryRefresh";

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

describe("SummaryReadQueue", () => {
  /** Reads that stay open until the test answers them. */
  function harness(rank: (peer: string) => number = () => 0, limit?: number) {
    const started: string[] = [];
    const answers = new Map<string, () => void>();
    let active = 0;
    let peak = 0;
    const queue = new SummaryReadQueue(
      (peer) => {
        started.push(peer);
        peak = Math.max(peak, ++active);
        return new Promise<void>((resolve) => {
          answers.set(peer, () => {
            --active;
            resolve();
          });
        });
      },
      rank,
      limit,
    );
    const answer = async (peer: string) => {
      answers.get(peer)!();
      answers.delete(peer);
      await Promise.resolve();
      await Promise.resolve();
    };
    return { queue, started, answer, peak: () => peak };
  }

  const peers = Array.from({ length: 300 }, (_, index) => `peer-${index}`);

  it("reads a full notice's hundreds of conversations a few at a time", async () => {
    const { queue, started, answer, peak } = harness();
    queue.setOpen(true);
    queue.add(peers);
    expect(started).toHaveLength(SUMMARY_READS);

    for (let step = 0; step < peers.length; step++) await answer(started[step]);

    expect(started).toHaveLength(peers.length);
    expect(peak()).toBe(SUMMARY_READS);
  });

  it("reads the visible and newest first, then the rest in the order added", async () => {
    const ranks: Record<string, number> = { "peer-7": 1_000, "peer-3": 500, "peer-9": 500 };
    const { queue, started, answer } = harness((peer) => ranks[peer] ?? 0, 1);
    queue.setOpen(true);
    queue.add(["peer-1", "peer-2", "peer-3", "peer-7", "peer-9", "peer-4"]);

    for (let step = 0; step < 6; step++) await answer(started[step]);

    expect(started).toEqual(["peer-7", "peer-3", "peer-9", "peer-1", "peer-2", "peer-4"]);
  });

  it("reads a conversation that waits twice once", async () => {
    const { queue, started, answer } = harness(() => 0, 1);
    queue.setOpen(true);
    queue.add(["busy"]);
    queue.add(["a", "b"]);
    queue.add(["a", "b", "a"]);

    await answer("busy");
    await answer("a");
    await answer("b");

    expect(started).toEqual(["busy", "a", "b"]);
  });

  it("reads a later conversation notice while a full notice's reads still wait", async () => {
    const { queue, started, answer } = harness((peer) => (peer === "hot" ? 1 : 0), 1);
    queue.setOpen(true);
    queue.add(peers.slice(0, 5));
    queue.add(["hot"]);

    await answer(started[0]);
    expect(started[1]).toBe("hot");
    await answer("hot");
    await answer(started[2]);
    expect(started).toHaveLength(4);
  });

  it("starts nothing while closed, and closing drops what waits", async () => {
    const { queue, started, answer } = harness(() => 0, 1);
    queue.add(["early"]);
    expect(started).toEqual([]);

    queue.setOpen(true);
    queue.add(["a", "b", "c"]);
    expect(started).toEqual(["a"]);

    queue.setOpen(false);
    await answer("a");
    expect(started).toEqual(["a"]);

    queue.setOpen(true);
    queue.add(["d"]);
    expect(started).toEqual(["a", "d"]);
  });

  it("keeps reading after a read rejects", async () => {
    const started: string[] = [];
    const queue = new SummaryReadQueue(
      (peer) => {
        started.push(peer);
        return peer === "broken" ? Promise.reject(new Error("gone")) : Promise.resolve();
      },
      () => 0,
      1,
    );
    queue.setOpen(true);
    queue.add(["broken", "a", "b"]);
    for (let turn = 0; turn < 6; turn++) await Promise.resolve();
    expect(started).toEqual(["broken", "a", "b"]);
  });
});
