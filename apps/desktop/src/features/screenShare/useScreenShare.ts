// React's view of screen sharing (T13, SS5 and SS6): the share controller's and the watch
// controller's states for `useSyncExternalStore`, what this device can share, and the one question
// the calls ask of the share -- whether it is going, which the calls' words depend on.

import { useEffect, useRef, useState, useSyncExternalStore } from "react";

import type { ShareNotice, StreamPeer } from "../../bridge/screenShareBridge";

import { screenShareCapabilities, type ScreenShareCapabilities } from "./capabilityProbe";
import { liveBadgeMode, type LiveBadgeMode } from "./liveBadgeModel";
import { screenPublisher } from "./publishers";
import type { ShareController, ShareControllerState } from "./shareController";
import { SHARER_WEAK_MS, viewerCause, type StreamHealthCause } from "./streamHealth";
import { watchController, type WatchController, type WatchState } from "./watchController";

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

export function useWatchState(controller: WatchController = watchController): WatchState {
  return useSyncExternalStore(
    controller.subscribe,
    controller.getState,
    controller.getState,
  );
}

export function useWatchSelector<Selected extends string | number | boolean | null>(
  select: (state: WatchState) => Selected,
): Selected {
  const snapshot = () => select(watchController.getState());
  return useSyncExternalStore(watchController.subscribe, snapshot, snapshot);
}

/** What the LIVE badge of `peer` does now (`liveBadgeModel.ts`). */
export function useLiveBadgeMode(
  peer: StreamPeer,
  facts: { own: boolean; blocked: boolean },
): LiveBadgeMode {
  return useWatchSelector((state) => liveBadgeMode(state, peer, facts));
}

/**
 * What is wrong with this device's own stream, for its LIVE badge's dot: the last lowering of the
 * quality, for `SHARER_WEAK_MS` (the backend never says it recovered). What was there when the
 * badge mounted is not news.
 */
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
export function useWatchHealthCause(): StreamHealthCause | null {
  return useWatchSelector((state) => viewerCause(state.notice, state.catchingUp));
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
  return capabilities?.canCapture === true || sharing;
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
 * only where `canCapture` is true. `enabled` is false for an owner that has no call to serve yet:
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
