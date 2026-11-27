// Drawing on a shared screen, as the page holds it (`drawModel.ts` for the rules): each watched
// screen's own Draw state by media key, the strokes other viewers drew on it (handed to the
// layer that shows them, never kept in React state), and this device's share's requests and
// drawers. The share and the registry write it; the tiles, the toasts and the overlay read it.

import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import type { DrawStatus, DrawnStroke, Drawer, StreamPeer } from "../../bridge/screenShareBridge";

import { NO_DRAW, drawAnswered, drawAsked, type ViewerDraw } from "./drawModel";

interface DrawState {
  viewers: Readonly<Record<string, ViewerDraw>>;
  requests: readonly StreamPeer[];
  drawing: readonly Drawer[];
}

const NOBODY: readonly StreamPeer[] = [];
const NO_DRAWERS: readonly Drawer[] = [];

export const drawStore = createStore<DrawState>()(() => ({
  viewers: {},
  requests: NOBODY,
  drawing: NO_DRAWERS,
}));

type StrokeListener = (stroke: DrawnStroke) => void;
const strokeListeners = new Map<string, Set<StrokeListener>>();

function setViewer(key: string, next: ViewerDraw | null): void {
  const viewers = { ...drawStore.getState().viewers };
  if (next === null) delete viewers[key];
  else viewers[key] = next;
  drawStore.setState({ viewers });
}

function viewerOf(key: string): ViewerDraw {
  return drawStore.getState().viewers[key] ?? NO_DRAW;
}

export const draws = {
  /** The host took this device's request to draw on `key`'s screen. */
  asked(key: string): void {
    setViewer(key, drawAsked(viewerOf(key)));
  },
  /** The publisher of `key` answered. */
  answered(key: string, status: DrawStatus, color: number): void {
    setViewer(key, drawAnswered(viewerOf(key), status, color, Date.now()));
  },
  /** A no's notice was shown. */
  refusalSeen(key: string): void {
    const draw = viewerOf(key);
    if (draw.refused !== null) setViewer(key, { ...draw, refused: null });
  },
  /** The watch of `key` is over: its drawing ends with it. */
  watchEnded(key: string): void {
    if (key in drawStore.getState().viewers) setViewer(key, null);
  },
  /** Another viewer's stroke on `key`'s screen. */
  remoteStroke(key: string, stroke: DrawnStroke): void {
    for (const listener of strokeListeners.get(key) ?? []) listener(stroke);
  },
  /** Follows the other viewers' strokes on `key`'s screen. */
  onRemoteStroke(key: string, listener: StrokeListener): () => void {
    const listeners = strokeListeners.get(key) ?? new Set<StrokeListener>();
    listeners.add(listener);
    strokeListeners.set(key, listeners);
    return () => {
      listeners.delete(listener);
      if (listeners.size === 0) strokeListeners.delete(key);
    };
  },
  /** This device's share: who asks and who draws now. */
  sharerDrawers(requests: readonly StreamPeer[], drawing: readonly Drawer[]): void {
    drawStore.setState({
      requests: requests.length === 0 ? NOBODY : requests,
      drawing: drawing.length === 0 ? NO_DRAWERS : drawing,
    });
  },
  /** This device's share ended: every request and grant with it. */
  sharerEnded(): void {
    drawStore.setState({ requests: NOBODY, drawing: NO_DRAWERS });
  },
};

/** This device's drawing on the screen of `key`. */
export function useViewerDraw(key: string | null): ViewerDraw {
  return useStore(drawStore, (state) => (key === null ? NO_DRAW : state.viewers[key] ?? NO_DRAW));
}

/** Who draws on this device's share now. */
export function useSharerDrawing(): readonly Drawer[] {
  return useStore(drawStore, (state) => state.drawing);
}

/** Who asks to draw on this device's share now, oldest first. */
export function useDrawRequests(): readonly StreamPeer[] {
  return useStore(drawStore, (state) => state.requests);
}
