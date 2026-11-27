// The sharer's side of drawing on its shared screen (`drawStore.ts`, `drawModel.ts`): the share's
// requests and drawers go to the store, and while anyone draws, the strokes go to the overlay
// window over the shared monitor (`src-tauri/src/screen_share_overlay.rs`), batched once per
// frame. One screen share runs at a time, so this is one object; a share's end clears it all.

import {
  drawOnOverlay,
  hideDrawOverlay,
  showDrawOverlay,
  type DrawnStroke,
  type Drawer,
  type OverlayStroke,
  type OverlayTarget,
  type SharerHandlers,
  type StreamPeer,
} from "../../bridge/screenShareBridge";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

import { strokeKey } from "./drawModel";
import { draws } from "./drawStore";

/** Strokes wait at most this long to go to the overlay together. */
const OVERLAY_FLUSH_MS = 16;

export interface ShareDrawHost {
  showOverlay(target: OverlayTarget): Promise<boolean>;
  hideOverlay(): Promise<void>;
  drawOverlay(strokes: readonly OverlayStroke[]): Promise<void>;
  setTimeout(run: () => void, ms: number): number;
  clearTimeout(timer: number): void;
  /** Whether this platform has an overlay window at all (desktop). */
  overlay: boolean;
}

export interface ShareDraw {
  /** The handlers a screen share's channel adds; `target` says what the capture shares. */
  handlers(target: () => OverlayTarget): Pick<SharerHandlers, "onDrawers" | "onStroke">;
  /** The share ended, whichever way: requests, grants, the overlay and its timer go. */
  end(): void;
}

export function createShareDraw(host: ShareDrawHost): ShareDraw {
  /** Bumped by every share and every end, so a late answer of an old one changes nothing. */
  let epoch = 0;
  let overlay: "closed" | "opening" | "open" = "closed";
  let waiting: OverlayStroke[] = [];
  let timer: number | null = null;

  const clearTimer = () => {
    if (timer !== null) host.clearTimeout(timer);
    timer = null;
  };

  const close = () => {
    clearTimer();
    waiting = [];
    if (overlay !== "closed") {
      overlay = "closed";
      void host.hideOverlay().catch(() => undefined);
    }
  };

  const flush = () => {
    timer = null;
    if (overlay === "opening") {
      timer = host.setTimeout(flush, OVERLAY_FLUSH_MS);
      return;
    }
    const strokes = waiting;
    waiting = [];
    if (overlay === "open") void host.drawOverlay(strokes).catch(() => undefined);
  };

  const open = (target: OverlayTarget) => {
    if (!host.overlay || overlay !== "closed") return;
    overlay = "opening";
    const asked = epoch;
    void host.showOverlay(target).then(
      (shown) => {
        if (asked !== epoch || overlay !== "opening") {
          // A hide that ran while the window was still being built found
          // nothing to close: the late answer closes what it opened.
          if (shown && overlay === "closed") void host.hideOverlay().catch(() => undefined);
          return;
        }
        overlay = shown ? "open" : "closed";
      },
      () => {
        if (asked === epoch && overlay === "opening") overlay = "closed";
      },
    );
  };

  return {
    handlers(target) {
      epoch += 1;
      const mine = epoch;
      return {
        onDrawers: (requests: StreamPeer[], drawing: Drawer[]) => {
          if (mine !== epoch) return;
          draws.sharerDrawers(requests, drawing);
          if (drawing.length > 0) open(target());
          else close();
        },
        onStroke: (stroke: DrawnStroke) => {
          if (mine !== epoch || overlay === "closed") return;
          waiting.push({
            key: strokeKey(stroke.drawer, stroke.stroke),
            color: stroke.color,
            width: stroke.width,
            end: stroke.end,
            points: stroke.points,
          });
          if (timer === null) timer = host.setTimeout(flush, OVERLAY_FLUSH_MS);
        },
      };
    },
    end() {
      epoch += 1;
      close();
      draws.sharerEnded();
    },
  };
}

/** The app's one screen share's drawing. */
export const screenShareDraw: ShareDraw = createShareDraw({
  showOverlay: showDrawOverlay,
  hideOverlay: hideDrawOverlay,
  drawOverlay: drawOnOverlay,
  setTimeout: (run, ms) => window.setTimeout(run, ms),
  clearTimeout: (timer) => window.clearTimeout(timer),
  overlay: !isMobileRuntime(),
});
