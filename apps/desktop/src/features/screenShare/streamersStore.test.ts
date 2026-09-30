import { describe, expect, it, vi } from "vitest";

import type { StreamPeer } from "../../bridge/screenShareBridge";

import { createStreamersStore, peerKey, streamersKey } from "./streamersStore";

const AIKO: StreamPeer = { accountId: "account-aiko", deviceId: "device-aiko" };
const KENJI: StreamPeer = { accountId: "account-kenji", deviceId: "device-kenji" };

/** A read the test answers by hand, one call at a time. */
function reads() {
  const calls: {
    spaceId: string;
    channelId: string;
    resolve(streamers: StreamPeer[]): void;
    reject(error: unknown): void;
  }[] = [];
  const read = vi.fn(
    (spaceId: string, channelId: string) =>
      new Promise<StreamPeer[]>((resolve, reject) => {
        calls.push({ spaceId, channelId, resolve, reject });
      }),
  );
  return { read, calls };
}

const entryOf = (store: ReturnType<typeof createStreamersStore>, channel = "voice") =>
  store.store.getState().entries[streamersKey("space", channel)];

describe("who is live in a voice channel", () => {
  it("names a device the way the voice rows do", () => {
    expect(peerKey(AIKO)).toBe("account-aiko:device-aiko");
  });

  it("reads a channel and keeps who is live there", async () => {
    const { read, calls } = reads();
    const store = createStreamersStore(read);
    const loading = store.fetch("space", "voice");
    expect(entryOf(store)).toMatchObject({ status: "loading", streamers: [] });
    calls[0]?.resolve([AIKO]);
    await loading;
    expect(entryOf(store)).toMatchObject({ status: "ready", streamers: [AIKO], errorCode: null });
    expect(store.channelsWith(AIKO)).toEqual([{ spaceId: "space", channelId: "voice" }]);
    expect(store.channelsWith(KENJI)).toEqual([]);
  });

  it("keeps the last answer when a read fails, and says so", async () => {
    const { read, calls } = reads();
    const store = createStreamersStore(read);
    const first = store.fetch("space", "voice");
    calls[0]?.resolve([AIKO]);
    await first;
    const second = store.fetch("space", "voice");
    calls[1]?.reject({ code: "screen_share_settings_unavailable" });
    await second;
    expect(entryOf(store)).toMatchObject({
      status: "error",
      streamers: [AIKO],
      errorCode: "screen_share_settings_unavailable",
    });
  });

  it("coalesces reads of one channel: one in flight, one more behind it", async () => {
    const { read, calls } = reads();
    const store = createStreamersStore(read);
    const first = store.fetch("space", "voice");
    const second = store.fetch("space", "voice");
    const third = store.fetch("space", "voice");
    expect(read).toHaveBeenCalledTimes(1);
    calls[0]?.resolve([AIKO]);
    await Promise.resolve();
    await Promise.resolve();
    expect(read).toHaveBeenCalledTimes(2);
    calls[1]?.resolve([AIKO, KENJI]);
    await Promise.all([first, second, third]);
    expect(entryOf(store)?.streamers).toEqual([AIKO, KENJI]);
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("reads different channels side by side", async () => {
    const { read, calls } = reads();
    const store = createStreamersStore(read);
    const one = store.fetch("space", "voice");
    const two = store.fetch("space", "stage");
    expect(read).toHaveBeenCalledTimes(2);
    calls[1]?.resolve([KENJI]);
    calls[0]?.resolve([AIKO]);
    await Promise.all([one, two]);
    expect(entryOf(store, "voice")?.streamers).toEqual([AIKO]);
    expect(entryOf(store, "stage")?.streamers).toEqual([KENJI]);
  });

  it("reads again only a channel that was read before", async () => {
    const { read, calls } = reads();
    const store = createStreamersStore(read);
    store.refreshCached("space", "voice");
    expect(read).not.toHaveBeenCalled();
    const first = store.fetch("space", "voice");
    calls[0]?.resolve([]);
    await first;
    store.refreshCached("space", "voice");
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("forgets everything on a reset, and drops an answer that was still on its way", async () => {
    const { read, calls } = reads();
    const store = createStreamersStore(read);
    const pending = store.fetch("space", "voice");
    store.reset();
    calls[0]?.resolve([AIKO]);
    await pending;
    expect(store.store.getState().entries).toEqual({});
    expect(store.channelsWith(AIKO)).toEqual([]);
    // The channel can be read afresh afterwards.
    const again = store.fetch("space", "voice");
    calls[1]?.resolve([KENJI]);
    await again;
    expect(entryOf(store)?.streamers).toEqual([KENJI]);
  });
});
