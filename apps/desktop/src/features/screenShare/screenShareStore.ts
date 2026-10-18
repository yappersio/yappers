// What the backend says about screen sharing in this device's call (T13, SS5): the streams the
// call's peers announced, this device's own share, and whom it watches. The backend owns it; a read
// or the `screen-share-changed` event brings it, and the newest of the two that arrives is kept,
// so a late read never undoes an event that came before it.
//
// A DM call has no channel to read who is live from, so its "<name> is sharing their screen" comes
// from `streams` here; a Space voice channel's LIVE badges come from `streamersStore.ts`.

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import type { AnnouncedStream, ScreenShareState, StreamPeer } from "../../bridge/screenShareBridge";

export const NO_SCREEN_SHARE: ScreenShareState = { live: null, watching: null, streams: [] };

export interface ScreenShareStoreState {
  state: ScreenShareState;
  /** Counts what was applied, so a read that started before an event is not applied after it. */
  version: number;
  /** An event: always the newest word. */
  applyEvent(state: ScreenShareState): void;
  /** A read that started when the version was `since`: kept only if nothing newer arrived. */
  applyRead(state: ScreenShareState, since: number): void;
  reset(): void;
}

export type ScreenShareStore = StoreApi<ScreenShareStoreState>;

export function createScreenShareStore(): ScreenShareStore {
  return createStore<ScreenShareStoreState>()((set, get) => ({
    state: NO_SCREEN_SHARE,
    version: 0,
    applyEvent: (state) => set({ state, version: get().version + 1 }),
    applyRead: (state, since) => {
      if (get().version !== since) return;
      set({ state, version: since + 1 });
    },
    reset: () => set({ state: NO_SCREEN_SHARE, version: get().version + 1 }),
  }));
}

/** The app's one screen share store. */
export const screenShareStore: ScreenShareStore = createScreenShareStore();

/** The stream `accountId` announced in this call, if any (a DM call's one possible sharer). */
export function announcedStreamOf(
  streams: readonly AnnouncedStream[],
  accountId: string,
): AnnouncedStream | null {
  return streams.find((stream) => stream.sharer.accountId === accountId) ?? null;
}

const NOBODY: readonly AnnouncedStream[] = [];

/** The streams the call's peers announced now. */
export function useAnnouncedStreams(): readonly AnnouncedStream[] {
  return useStore(screenShareStore, (store) =>
    store.state.streams.length === 0 ? NOBODY : store.state.streams,
  );
}

/** The device `accountId` shares from in this call, `null` when it shares nothing. */
export function useAnnouncedSharer(accountId: string): StreamPeer | null {
  const stream = useStore(screenShareStore, (store) =>
    announcedStreamOf(store.state.streams, accountId),
  );
  return stream?.sharer ?? null;
}

/** The device `accountId` shares its screen from, `null` while it shares none (a camera is none). */
export function useAnnouncedScreenSharer(accountId: string): StreamPeer | null {
  const stream = useStore(screenShareStore, (store) =>
    announcedStreamOf(store.state.streams, accountId),
  );
  return stream === null || stream.info.source === "camera" ? null : stream.sharer;
}
