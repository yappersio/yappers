import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { ScopedTypingChanged } from "../../bridge/scopedPresenceBridge";

import { currentScopedTypers, watchScopedTyping } from "./scopedTypingWatch";

const SPACE = "a".repeat(64);
const CHANNEL = "b".repeat(64);
const OTHER_CHANNEL = "c".repeat(64);
const MERT = "d".repeat(64);
const DENIZ = "e".repeat(64);

const bridge = vi.hoisted(() => ({
  listen: vi.fn<(handler: (event: ScopedTypingChanged) => void) => Promise<() => void>>(),
  read: vi.fn<(spaceId: string, channelId: string) => Promise<ScopedTypingChanged>>(),
  handler: null as ((event: ScopedTypingChanged) => void) | null,
  stop: vi.fn(),
}));

vi.mock("../../bridge/scopedPresenceBridge", () => ({
  listenForScopedTyping: (handler: (event: ScopedTypingChanged) => void) => {
    bridge.handler = handler;
    return bridge.listen(handler);
  },
  scopedChannelTypers: bridge.read,
}));

interface Deferred<T> {
  promise: Promise<T>;
  resolve(value: T): void;
  reject(error: unknown): void;
}

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, resolve, reject };
}

async function settle(): Promise<void> {
  for (let turn = 0; turn < 8; turn += 1) await Promise.resolve();
}

function typers(accountIds: string[], channelId = CHANNEL): ScopedTypingChanged {
  return { spaceId: SPACE, channelId, accountIds };
}

const stops: (() => void)[] = [];

function watch(channelId = CHANNEL): () => void {
  const stop = watchScopedTyping(SPACE, channelId);
  stops.push(stop);
  return stop;
}

describe("the typers of the channels on screen", () => {
  beforeEach(() => {
    bridge.listen.mockReset().mockResolvedValue(bridge.stop);
    bridge.read.mockReset().mockResolvedValue(typers([]));
    bridge.stop.mockReset();
    bridge.handler = null;
  });

  afterEach(async () => {
    for (const stop of stops.splice(0)) stop();
    await settle();
  });

  it("reads a channel once the listener stands, and shows what the read reports", async () => {
    const listening = deferred<() => void>();
    bridge.listen.mockReturnValue(listening.promise);
    bridge.read.mockResolvedValue(typers([MERT, DENIZ]));
    watch();
    expect(currentScopedTypers(SPACE, CHANNEL)).toBeNull();
    await settle();
    // The read waits for the listener, so no change falls between the two.
    expect(bridge.read).not.toHaveBeenCalled();
    listening.resolve(bridge.stop);
    await settle();
    expect(bridge.read).toHaveBeenCalledTimes(1);
    expect(bridge.read).toHaveBeenCalledWith(SPACE, CHANNEL);
    expect(currentScopedTypers(SPACE, CHANNEL)).toEqual([MERT, DENIZ]);
  });

  it("replaces the channel's list at each event, and an empty one clears it", async () => {
    watch();
    await settle();
    bridge.handler?.(typers([MERT]));
    expect(currentScopedTypers(SPACE, CHANNEL)).toEqual([MERT]);
    bridge.handler?.(typers([DENIZ, MERT]));
    expect(currentScopedTypers(SPACE, CHANNEL)).toEqual([DENIZ, MERT]);
    bridge.handler?.(typers([]));
    expect(currentScopedTypers(SPACE, CHANNEL)).toEqual([]);
  });

  it("drops the events of unwatched channels, and keeps each list to its channel", async () => {
    watch();
    await settle();
    bridge.handler?.(typers([MERT], OTHER_CHANNEL));
    expect(currentScopedTypers(SPACE, OTHER_CHANNEL)).toBeNull();
    expect(currentScopedTypers(SPACE, CHANNEL)).toEqual([]);
    watch(OTHER_CHANNEL);
    await settle();
    // Watching the second channel read it; the first channel's list was not touched.
    bridge.handler?.(typers([DENIZ], OTHER_CHANNEL));
    expect(currentScopedTypers(SPACE, OTHER_CHANNEL)).toEqual([DENIZ]);
    expect(currentScopedTypers(SPACE, CHANNEL)).toEqual([]);
  });

  it("lets an event that lands while a read is out win over the read", async () => {
    const answer = deferred<ScopedTypingChanged>();
    bridge.read.mockReturnValue(answer.promise);
    watch();
    await settle();
    expect(bridge.read).toHaveBeenCalledTimes(1);
    bridge.handler?.(typers([MERT]));
    // The read was asked before the change and answers after it: it must not put the past back.
    answer.resolve(typers([]));
    await settle();
    expect(currentScopedTypers(SPACE, CHANNEL)).toEqual([MERT]);
  });

  it("drops a read that answers after its view left", async () => {
    const answer = deferred<ScopedTypingChanged>();
    bridge.read.mockReturnValue(answer.promise);
    const stop = watch();
    await settle();
    stop();
    answer.resolve(typers([MERT]));
    await settle();
    expect(currentScopedTypers(SPACE, CHANNEL)).toBeNull();
    // A new view starts from nothing, not from what the old one left.
    bridge.read.mockResolvedValue(typers([]));
    watch();
    await settle();
    expect(currentScopedTypers(SPACE, CHANNEL)).toEqual([]);
  });

  it("shares one watch and one listener between views, and stops with the last", async () => {
    const first = watch();
    const second = watch();
    await settle();
    expect(bridge.listen).toHaveBeenCalledTimes(1);
    expect(bridge.read).toHaveBeenCalledTimes(1);
    bridge.handler?.(typers([MERT]));
    first();
    first();
    await settle();
    expect(currentScopedTypers(SPACE, CHANNEL)).toEqual([MERT]);
    expect(bridge.stop).not.toHaveBeenCalled();
    second();
    await settle();
    expect(currentScopedTypers(SPACE, CHANNEL)).toBeNull();
    expect(bridge.stop).toHaveBeenCalledTimes(1);
  });

  it("listens again for a view that comes after the last one left", async () => {
    watch()();
    await settle();
    watch();
    await settle();
    expect(bridge.listen).toHaveBeenCalledTimes(2);
    expect(bridge.stop).toHaveBeenCalledTimes(1);
  });

  it("shows no typers after a read that failed, until the channel's next event", async () => {
    bridge.read.mockRejectedValue(new Error("account locked"));
    watch();
    await settle();
    expect(currentScopedTypers(SPACE, CHANNEL)).toBeNull();
    bridge.handler?.(typers([DENIZ]));
    expect(currentScopedTypers(SPACE, CHANNEL)).toEqual([DENIZ]);
  });

  it("still reads a channel without the event channel, and listens again next time", async () => {
    bridge.listen.mockRejectedValueOnce(new Error("no event system"));
    bridge.read.mockResolvedValue(typers([MERT]));
    const stop = watch();
    await settle();
    expect(currentScopedTypers(SPACE, CHANNEL)).toEqual([MERT]);
    stop();
    await settle();
    watch();
    await settle();
    expect(bridge.listen).toHaveBeenCalledTimes(2);
  });
});
