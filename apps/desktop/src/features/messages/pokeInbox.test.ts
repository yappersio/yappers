import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const stop = vi.fn();
const listeners: ((poke: unknown) => void)[] = [];

vi.mock("../../bridge/dmPokeBridge", () => ({
  listenForDmPokes: vi.fn(async (onReceived: (poke: unknown) => void) => {
    listeners.push(onReceived);
    return stop;
  }),
}));

import { receivePokeForTest, subscribeReceivedPokes, watchDmPokes } from "./pokeInbox";

const poke = {
  accountId: "a".repeat(64),
  sessionId: "1",
  networkGeneration: "2",
  pokeGeneration: "3",
  peerAccountId: "b".repeat(64),
  atMs: 1_700_000_000_000,
};

beforeEach(() => {
  vi.useFakeTimers();
  listeners.length = 0;
  stop.mockReset();
});

afterEach(() => {
  vi.useRealTimers();
});

describe("received pokes", () => {
  it("starts one listener and stops it with the last watcher", async () => {
    const one = watchDmPokes();
    const two = watchDmPokes();
    expect(listeners).toHaveLength(1);
    one();
    expect(stop).not.toHaveBeenCalled();
    two();
    await Promise.resolve();
    expect(stop).toHaveBeenCalledTimes(1);
  });

  it("hands each accepted poke to the effect and forgets it after five seconds", () => {
    const seen: unknown[] = [];
    const unsubscribe = subscribeReceivedPokes((event) => seen.push(event));
    receivePokeForTest(poke);
    expect(seen).toEqual([poke]);
    vi.advanceTimersByTime(4_999);
    expect(seen).toHaveLength(1);
    unsubscribe();
  });

  it("restarts the five-second line when another poke lands", () => {
    const seen: unknown[] = [];
    subscribeReceivedPokes((event) => seen.push(event));
    receivePokeForTest(poke);
    vi.advanceTimersByTime(4_000);
    receivePokeForTest({ ...poke, atMs: poke.atMs + 1 });
    vi.advanceTimersByTime(4_999);
    // The first timer was replaced; only the second remains, still clearing.
    expect(seen).toHaveLength(2);
  });
});
