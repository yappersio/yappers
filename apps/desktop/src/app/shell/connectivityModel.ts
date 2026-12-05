// What the shell says when the device loses its connection. Two real signals
// feed it: the operating system's own network state (`navigator.onLine` and
// its `online` / `offline` events, which follow the adapters going down or
// the cable coming out) and the backend's network service state from the
// snapshot. A call's own link state (the voice call notices) is read where the
// call is shown; it does not go through here. Messages keep queueing as
// pending while offline, so the notice is calm: it informs, it blocks nothing.

import { createStore } from "zustand/vanilla";
import { useSyncExternalStore } from "react";

import type { AppSnapshot } from "../../bridge/backend";

export type ConnectivityKind = "offline" | "reconnecting" | "back";

/**
 * The notice to show, or `null` for none (pure). `online` is the OS state,
 * `hadOffline` whether this window lost the connection and has not yet shown
 * the way back, `network` the backend service state.
 */
export function connectivityNotice(input: {
  online: boolean;
  hadOffline: boolean;
  network: AppSnapshot["backend"]["network"]["state"] | null;
}): ConnectivityKind | null {
  if (!input.online) return "offline";
  if (!input.hadOffline) return null;
  return input.network === "ready" || input.network === null ? "back" : "reconnecting";
}

export interface ConnectivityState {
  /** The operating system's view: some network is up. */
  online: boolean;
  /** The connection was lost since the last "back online" notice ended. */
  hadOffline: boolean;
}

function osOnline(): boolean {
  return typeof navigator === "undefined" || navigator.onLine !== false;
}

export const connectivityStore = createStore<ConnectivityState>()(() => ({
  online: osOnline(),
  hadOffline: !osOnline(),
}));

export function setOsOnline(online: boolean): void {
  connectivityStore.setState((state) => ({ online, hadOffline: state.hadOffline || !online }));
}

/** The "back online" notice ended: forget the outage. */
export function clearOutage(): void {
  connectivityStore.setState({ hadOffline: false });
}

if (typeof window !== "undefined") {
  window.addEventListener("online", () => setOsOnline(true));
  window.addEventListener("offline", () => setOsOnline(false));
}

function currentlyOnline(): boolean {
  return connectivityStore.getState().online;
}

/** Whether the device is offline now, for places that show a call's or a send's state. */
export function useOffline(): boolean {
  const online = useSyncExternalStore(connectivityStore.subscribe, currentlyOnline, currentlyOnline);
  return !online;
}
