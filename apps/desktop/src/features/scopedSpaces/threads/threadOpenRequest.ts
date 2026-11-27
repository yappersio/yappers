// Two small hand-offs between the thread surfaces and the rest of the app (docs/design/threads.md):
// a request to open a thread (a system notification's click, which arrives outside the Space
// scene) and the thread the window shows now (so a notification for it is redundant while the
// window is focused). Plain stores: the scene reads and writes them from effects.

import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

/** A thread to open. */
export interface ThreadOpenRequest {
  spaceId: string;
  channelId: string;
  anchor: string;
}

const requestStore = createStore<{ request: ThreadOpenRequest | null }>(() => ({ request: null }));
const shownStore = createStore<{ shown: ThreadOpenRequest | null }>(() => ({ shown: null }));

/** Asks the Space scene to open `request` as soon as it is on screen. */
export function requestThreadOpen(request: ThreadOpenRequest): void {
  requestStore.setState({ request });
}

/** The pending request for `spaceId`, if any. */
export function useThreadOpenRequest(spaceId: string): ThreadOpenRequest | null {
  return useStore(requestStore, (state) => (state.request?.spaceId === spaceId ? state.request : null));
}

/** Takes `request` off the queue (once the scene has acted on it). */
export function clearThreadOpenRequest(request: ThreadOpenRequest): void {
  if (requestStore.getState().request === request) requestStore.setState({ request: null });
}

/** The thread the window shows, or null. */
export function setShownThread(shown: ThreadOpenRequest | null): void {
  shownStore.setState({ shown });
}

export function shownThread(): ThreadOpenRequest | null {
  return shownStore.getState().shown;
}
