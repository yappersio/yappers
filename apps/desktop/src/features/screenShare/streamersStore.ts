// Who is live in a voice channel (T13, SS5; `docs/design/screen-share.md`, "Wire additions"): the
// LIVE badge every reader of a channel shows, in the channel or not. The backend answers
// `getScreenShareStreamers(spaceId, channelId)` from the channel's signed voice states, so one
// read per voice channel the screen shows is enough; it is asked again when the channel's
// `spaceChannel` invalidation says a device joined, left, or went live (the scoped invalidation
// dispatcher calls `refreshCached`).
//
//   - An entry is written by a read that finishes and is never invented: a channel nobody read
//     has no badges. A read that fails keeps the last answer and says so.
//   - Reads of one channel coalesce: one in flight, and one more behind it for whatever asked
//     meanwhile, so a burst of invalidations costs two reads. A late answer never replaces a
//     newer one.
//   - `peerKey` is the device key the voice rows share (`scopedVoiceDeviceKey`).

import { useMemo } from "react";
import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import { commandErrorCode } from "../../bridge/backend";
import { getScreenShareStreamers, type StreamPeer } from "../../bridge/screenShareBridge";

/** One device's identity, in the format the voice rows use for it. */
export function peerKey(peer: StreamPeer): string {
  return `${peer.accountId}:${peer.deviceId}`;
}

export type StreamersStatus = "loading" | "ready" | "error";

export interface StreamersEntry {
  spaceId: string;
  channelId: string;
  status: StreamersStatus;
  streamers: readonly StreamPeer[];
  errorCode: string | null;
}

interface StreamersState {
  entries: Readonly<Record<string, StreamersEntry>>;
}

export function streamersKey(spaceId: string, channelId: string): string {
  return `${spaceId}:${channelId}`;
}

export interface StreamersStore {
  store: StoreApi<StreamersState>;
  /** Reads who is live in the channel, and keeps the answer. */
  fetch(spaceId: string, channelId: string): Promise<void>;
  /** Reads again only a channel that was read before: nothing shows a channel nobody read. */
  refreshCached(spaceId: string, channelId: string): void;
  /** Reads every channel that was read before (a full invalidation). */
  refreshAllCached(): void;
  /** The channels whose last answer listed `peer`. */
  channelsWith(peer: StreamPeer): { spaceId: string; channelId: string }[];
  /** Forgets every answer (another account). */
  reset(): void;
}

export function createStreamersStore(
  read: (spaceId: string, channelId: string) => Promise<StreamPeer[]>,
): StreamersStore {
  const store = createStore<StreamersState>()(() => ({ entries: {} }));
  const flights = new Map<string, { again: boolean; promise: Promise<void> }>();
  let epoch = 0;

  const put = (key: string, entry: StreamersEntry) =>
    store.setState((state) => ({ entries: { ...state.entries, [key]: entry } }));

  async function load(spaceId: string, channelId: string, mine: number): Promise<void> {
    const key = streamersKey(spaceId, channelId);
    const before = store.getState().entries[key];
    if (before === undefined) {
      put(key, { spaceId, channelId, status: "loading", streamers: [], errorCode: null });
    }
    try {
      const streamers = await read(spaceId, channelId);
      if (mine !== epoch) return;
      put(key, { spaceId, channelId, status: "ready", streamers, errorCode: null });
    } catch (error) {
      if (mine !== epoch) return;
      const kept = store.getState().entries[key]?.streamers ?? [];
      put(key, {
        spaceId,
        channelId,
        status: "error",
        streamers: kept,
        errorCode: commandErrorCode(error),
      });
    }
  }

  function fetch(spaceId: string, channelId: string): Promise<void> {
    const key = streamersKey(spaceId, channelId);
    const running = flights.get(key);
    if (running !== undefined) {
      running.again = true;
      return running.promise;
    }
    const mine = epoch;
    const flight = { again: false, promise: Promise.resolve() };
    flight.promise = (async () => {
      try {
        do {
          flight.again = false;
          await load(spaceId, channelId, mine);
        } while (flight.again && mine === epoch);
      } finally {
        if (flights.get(key) === flight) flights.delete(key);
      }
    })();
    flights.set(key, flight);
    return flight.promise;
  }

  return {
    store,
    fetch,
    refreshCached(spaceId, channelId) {
      if (store.getState().entries[streamersKey(spaceId, channelId)] === undefined) return;
      void fetch(spaceId, channelId);
    },
    refreshAllCached() {
      for (const entry of Object.values(store.getState().entries)) {
        void fetch(entry.spaceId, entry.channelId);
      }
    },
    channelsWith(peer) {
      const key = peerKey(peer);
      return Object.values(store.getState().entries)
        .filter((entry) => entry.streamers.some((streamer) => peerKey(streamer) === key))
        .map(({ spaceId, channelId }) => ({ spaceId, channelId }));
    },
    reset() {
      epoch += 1;
      flights.clear();
      store.setState({ entries: {} });
    },
  };
}

/** The app's one streamers store. */
export const streamers = createStreamersStore(getScreenShareStreamers);

/** The channels whose last answer listed `peer` (the watch controller asks after a lost link). */
export function loadedStreamerChannels(peer: StreamPeer): { spaceId: string; channelId: string }[] {
  return streamers.channelsWith(peer);
}

const NOBODY_LIVE: ReadonlySet<string> = new Set();

/**
 * The device keys live in a voice channel, from the last answer. A stable empty set where the
 * channel was not read (or `channelId` is `null`), so a row that reads it does not render again.
 */
export function useLiveKeys(spaceId: string | null, channelId: string | null): ReadonlySet<string> {
  const entry = useStore(streamers.store, (state) =>
    spaceId === null || channelId === null
      ? undefined
      : state.entries[streamersKey(spaceId, channelId)],
  );
  return useMemo(
    () =>
      entry === undefined || entry.streamers.length === 0
        ? NOBODY_LIVE
        : new Set(entry.streamers.map(peerKey)),
    [entry],
  );
}

/** Every channel's live device keys at once, for the channel list: by channel id. */
export function useLiveKeysByChannel(
  spaceId: string | null,
  channelIds: readonly string[],
): Readonly<Record<string, ReadonlySet<string>>> {
  const entries = useStore(streamers.store, (state) => state.entries);
  return useMemo(() => {
    const byChannel: Record<string, ReadonlySet<string>> = {};
    for (const channelId of channelIds) {
      const entry = spaceId === null ? undefined : entries[streamersKey(spaceId, channelId)];
      byChannel[channelId] =
        entry === undefined || entry.streamers.length === 0
          ? NOBODY_LIVE
          : new Set(entry.streamers.map(peerKey));
    }
    return byChannel;
  }, [spaceId, channelIds, entries]);
}
