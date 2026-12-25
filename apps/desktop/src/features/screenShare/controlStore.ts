// Remote control, as the page holds it (`controlModel.ts` for the rules): each watched screen's
// own control state by media key, this device's share's requests and controller, and whether the
// sharer's glow is on. The registry, the share and the toasts write it; the tiles, the overlay
// host and Settings read it.

import { useSyncExternalStore } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import type {
  ControlAvailability,
  ControlBlockedReason,
  ControlEndReason,
  ControlState,
  StreamPeer,
} from "../../bridge/screenShareBridge";
import { accountStorage } from "../../shared/storage/scopedStorage";

import { NO_CONTROL, controlAnswered, type ViewerControl, type ViewerControlStatus } from "./controlModel";

/** How long a controller rests after a no, as the host does. */
export const CONTROL_REST_MS = 10_000;
const GLOW_KEY = "hub.screenShare.controlGlow.v1";

interface ControlStoreState {
  viewers: Readonly<Record<string, ViewerControl>>;
  sharer: ControlState;
  availability: ControlAvailability;
  ended: { reason: ControlEndReason; seq: number } | null;
  blocked: { reason: ControlBlockedReason; seq: number } | null;
}

const NOBODY: readonly StreamPeer[] = [];
const NO_SHARER: ControlState = {
  requests: NOBODY,
  controller: null,
  allowShortcuts: false,
  availability: "unsupported",
};

export const controlStore = createStore<ControlStoreState>()(() => ({
  viewers: {},
  sharer: NO_SHARER,
  availability: "unsupported",
  ended: null,
  blocked: null,
}));

function setViewer(key: string, next: ViewerControl | null): void {
  const viewers = { ...controlStore.getState().viewers };
  if (next === null) delete viewers[key];
  else viewers[key] = next;
  controlStore.setState({ viewers });
}

function viewerOf(key: string): ViewerControl {
  return controlStore.getState().viewers[key] ?? NO_CONTROL;
}

export const controls = {
  /** This device asked to control `key`'s screen. */
  asked(key: string): void {
    setViewer(key, { ...viewerOf(key), own: "asked", answer: "none" });
  },
  /** The sharer of `key`'s screen answered, or who controls it now. */
  answered(key: string, update: ViewerControlStatus): void {
    setViewer(key, controlAnswered(viewerOf(key), update, Date.now(), CONTROL_REST_MS));
  },
  /** The host refused the request; the button goes away. */
  answerUnavailable(key: string): void {
    setViewer(key, { ...viewerOf(key), own: "idle", answer: "unavailable", availability: "unsupported" });
  },
  /** A refusal's notice was shown. */
  refusalSeen(key: string): void {
    const control = viewerOf(key);
    if (control.answer !== "none") setViewer(key, { ...control, answer: "none" });
  },
  /** The watch of `key` ended: its control state ends with it. */
  watchEnded(key: string): void {
    if (key in controlStore.getState().viewers) setViewer(key, null);
  },
  /** This device's share: who asks, who controls, and whether input can be injected. */
  sharerControls(state: ControlState): void {
    controlStore.setState({ sharer: state, availability: state.availability });
  },
  /** This device's share ended: requests and the controller with it. */
  sharerEnded(): void {
    controlStore.setState({ sharer: NO_SHARER });
  },
  /** Remote control ended on this device's share, for the notice. */
  ended(reason: ControlEndReason, seq: number): void {
    controlStore.setState({ ended: { reason, seq } });
  },
  /** A remote event was refused locally, for the sharer's notice. */
  blocked(reason: ControlBlockedReason, seq: number): void {
    controlStore.setState({ blocked: { reason, seq } });
  },
};

/** This device's control of the screen of `key`. */
export function useViewerControl(key: string | null): ViewerControl {
  return useStore(controlStore, (state) => (key === null ? NO_CONTROL : state.viewers[key] ?? NO_CONTROL));
}

/** This device's share's control requests and controller. */
export function useSharerControls(): ControlState {
  return useStore(controlStore, (state) => state.sharer);
}

/** The last control ending of this device's share, for the toast. */
export function useControlEnded(): { reason: ControlEndReason; seq: number } | null {
  return useStore(controlStore, (state) => state.ended);
}

/** The last locally refused remote event, for the sharer's notice. */
export function useControlBlocked(): { reason: ControlBlockedReason; seq: number } | null {
  return useStore(controlStore, (state) => state.blocked);
}

// -- The glow setting --

type Stored = Pick<Storage, "getItem" | "setItem" | "removeItem">;

/** The glow is on unless the person turned it off; the pill stays either way. */
export function readGlow(storage: Stored | null = accountStorage): boolean {
  try {
    return storage?.getItem(GLOW_KEY) !== "off";
  } catch {
    return true;
  }
}

export function writeGlow(on: boolean, storage: Stored | null = accountStorage): void {
  try {
    if (on) storage?.removeItem(GLOW_KEY);
    else storage?.setItem(GLOW_KEY, "off");
  } catch {
    // Blocked storage: the setting holds for this visit.
  }
}

const glowListeners = new Set<() => void>();
let glow = readGlow();

export const glowStore = {
  get(): boolean {
    return glow;
  },
  subscribe(listener: () => void): () => void {
    glowListeners.add(listener);
    return () => void glowListeners.delete(listener);
  },
  set(on: boolean): void {
    if (on === glow) return;
    glow = on;
    writeGlow(on);
    for (const listener of [...glowListeners]) listener();
  },
};

/** Whether the sharer's glow is on. Always true on a phone, where there is no overlay. */
export function useControlGlow(): boolean {
  return useSyncExternalStore(glowStore.subscribe, glowStore.get, glowStore.get);
}

/** The glow's colour: the current look's warning token, resolved for the overlay window. */
export function glowColorOf(): string {
  try {
    const value = getComputedStyle(document.documentElement).getPropertyValue("--hub-warning").trim();
    if (/^#([0-9a-f]{3}|[0-9a-f]{6})$/i.test(value) || /^rgba?\(/i.test(value)) return value;
  } catch {
    // No document (a test): the overlay's own default stands.
  }
  return "#ffc857";
}
