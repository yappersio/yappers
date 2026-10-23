import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  CATCH_UP_DELAY_MS,
  CATCH_UP_READS,
  CatchUpQueue,
  CoalescingTimer,
} from "./catchUpQueue";

describe("CoalescingTimer", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("runs once after the delay, however many pokes came in it", () => {
    const run = vi.fn();
    const timer = new CoalescingTimer(run);
    timer.poke();
    vi.advanceTimersByTime(CATCH_UP_DELAY_MS - 1);
    timer.poke();
    timer.poke();
    expect(run).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(run).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(CATCH_UP_DELAY_MS * 3);
    expect(run).toHaveBeenCalledTimes(1);
  });

  it("is not held back by a steady stream of pokes, and runs again for the next run", () => {
    const run = vi.fn();
    const timer = new CoalescingTimer(run);
    for (let step = 0; step < 10; step++) {
      timer.poke();
      vi.advanceTimersByTime(CATCH_UP_DELAY_MS / 3);
    }
    expect(run).toHaveBeenCalledTimes(3);
    vi.advanceTimersByTime(CATCH_UP_DELAY_MS);
    expect(run).toHaveBeenCalledTimes(4);
    timer.poke();
    vi.advanceTimersByTime(CATCH_UP_DELAY_MS);
    expect(run).toHaveBeenCalledTimes(5);
  });

  it("drops a run that waits when cancelled", () => {
    const run = vi.fn();
    const timer = new CoalescingTimer(run);
    timer.poke();
    timer.cancel();
    vi.advanceTimersByTime(CATCH_UP_DELAY_MS * 2);
    expect(run).not.toHaveBeenCalled();
    timer.poke();
    vi.advanceTimersByTime(CATCH_UP_DELAY_MS);
    expect(run).toHaveBeenCalledTimes(1);
  });
});

describe("CatchUpQueue", () => {
  /** Reads that stay open until the test answers them. */
  function harness(rank: (peer: string) => number = () => 0, limit?: number) {
    const started: string[] = [];
    const answers = new Map<string, () => void>();
    let active = 0;
    let peak = 0;
    const queue = new CatchUpQueue(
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
    expect(started).toHaveLength(CATCH_UP_READS);

    for (let step = 0; step < peers.length; step++) await answer(started[step]);

    expect(started).toHaveLength(peers.length);
    expect(peak()).toBe(CATCH_UP_READS);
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
    const queue = new CatchUpQueue(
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
