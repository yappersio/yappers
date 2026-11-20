// React's view of screen sharing (M6; design 4.11): the publishers' states and the subscription
// registry's per-entry state for `useSyncExternalStore`, what this device can share, and the one
// question the calls ask of the share -- whether it is going, which the calls' words depend on.

import { useEffect, useRef, useState, useSyncExternalStore } from "react";

import type { MediaTrack, ShareNotice, StreamPeer } from "../../bridge/screenShareBridge";

import { screenShareCapabilities, type ScreenShareCapabilities } from "./capabilityProbe";
import { canGoLive } from "./goLiveModel";
import { viewerCause, SHARER_WEAK_MS, type StreamHealthCause } from "./streamHealth";
import { screenPublisher } from "./publishers";
import type { ShareController, ShareControllerState } from "./shareController";
import {
  mediaKey, mediaRegistry, type MediaEntryState, type ViewerStats,
} from "./watchController";

// The controllers live in the page, so what a server render (the markup tests) sees is the same
// state the client reads: each hook passes its snapshot as its server snapshot too.

export function useShareState(publisher: ShareController = screenPublisher): ShareControllerState {
  return useSyncExternalStore(
    publisher.subscribe,
    publisher.getState,
    publisher.getState,
  );
}

/** One value of the share's state; keep it a primitive so an unrelated change does not render. */
export function useShareSelector<Selected extends string | number | boolean | null>(
  select: (state: ShareControllerState) => Selected,
  publisher: ShareController = screenPublisher,
): Selected {
  const snapshot = () => select(publisher.getState());
  return useSyncExternalStore(publisher.subscribe, snapshot, snapshot);
}

/** One subscription's state, by its media key. */
export function useMediaEntry(key: string): MediaEntryState {
  const snapshot = () => mediaRegistry.getState(key);
  return useSyncExternalStore(mediaRegistry.subscribe, snapshot, snapshot);
}

/** One subscription's state by peer and track. */
export function useMediaEntryState(peer: StreamPeer, track: MediaTrack): MediaEntryState {
  return useMediaEntry(mediaKey(peer, track));
}

/** The registry's version, for a view that reads several entries at once. */
export function useMediaVersion(): number {
  return useSyncExternalStore(mediaRegistry.subscribe, mediaRegistry.version,
    mediaRegistry.version);
}

/** What is wrong with this device's own stream, for its LIVE badge's dot. */
export function useShareHealthCause(
  publisher: ShareController = screenPublisher,
): StreamHealthCause | null {
  const seq = useShareSelector((state) => state.notice?.seq ?? 0, publisher);
  const kind = useShareSelector((state) => state.notice?.kind ?? null, publisher);
  const first = useRef(seq);
  const [lowered, setLowered] = useState<{ cause: ShareNotice } | null>(null);
  useEffect(() => {
    if (seq === first.current || kind === null || kind === "sound_blocked") return;
    setLowered({ cause: kind });
  }, [seq, kind]);
  useEffect(() => {
    if (lowered === null) return undefined;
    const timer = window.setTimeout(() => setLowered(null), SHARER_WEAK_MS);
    return () => window.clearTimeout(timer);
  }, [lowered]);
  return lowered?.cause ?? null;
}

/** What is wrong with the stream this device watches, for the LIVE badge's dot. */
export function useMediaHealthCause(key: string): StreamHealthCause | null {
  const state = useMediaEntry(key);
  return viewerCause(state.notice, state.catchingUp);
}

/** The 10 s numbers of one subscription, for a stage's Stats. */
export function useMediaStats(key: string): ViewerStats | null {
  return useMediaEntry(key).stats;
}

/** Whether this device's share is live or starting (a picker that is open is not one yet). */
export function useSharing(publisher: ShareController = screenPublisher): boolean {
  return useShareSelector(
    (state) => state.phase === "live" || state.phase === "starting",
    publisher,
  );
}

/**
 * Whether the Share screen control shows: this device can capture, or it shares (a share that
 * started stays stoppable however the capability moved).
 */
export function useShareScreenAvailable(
  publisher: ShareController = screenPublisher,
): boolean {
  const capabilities = useScreenShareCapabilities();
  const sharing = useShareSelector(
    (state) => state.phase === "live" || state.phase === "stopping",
    publisher,
  );
  return (capabilities !== null && canGoLive(capabilities)) || sharing;
}

// -- What this device can share -----------------------------------------------------------------

let known: ScreenShareCapabilities | null = null;
let loading = false;
const capabilityListeners = new Set<() => void>();

function capabilitySnapshot(): ScreenShareCapabilities | null {
  return known;
}

function loadCapabilities(): void {
  if (loading) return;
  loading = true;
  screenShareCapabilities.load().then(
    (capabilities) => {
      loading = false;
      known = capabilities;
      for (const listener of [...capabilityListeners]) listener();
    },
    () => {
      // A probe that failed leaves the device without sharing until something asks again.
      loading = false;
    },
  );
}

function capabilitySubscribe(listener: () => void): () => void {
  capabilityListeners.add(listener);
  // The probe is asked again while the device could not share: the host may not have installed
  // its capture guard when it was asked first (`capabilityProbe.ts`).
  if (known === null || !known.canCapture) loadCapabilities();
  return () => void capabilityListeners.delete(listener);
}

/**
 * What this device can share and watch: `null` until the probe has answered. "Share screen" shows
 * only where `canGoLive`: the screen is captured, or a video device is streamed. `enabled` is false for an owner that has no call to serve yet:
 * mounting the shell must not start the WebCodecs probe.
 */
export function useScreenShareCapabilities(enabled = true): ScreenShareCapabilities | null {
  return useSyncExternalStore(
    enabled ? capabilitySubscribe : NEVER_SUBSCRIBE,
    enabled ? capabilitySnapshot : NULL_CAPABILITIES,
    enabled ? capabilitySnapshot : NULL_CAPABILITIES,
  );
}

const NEVER_SUBSCRIBE = () => () => {};
const NULL_CAPABILITIES = () => null;

/** The last probe answer without subscribing; an action reads it, a screen never mounts it. */
export function screenShareCapabilitiesNow(): ScreenShareCapabilities | null {
  return known;
}
