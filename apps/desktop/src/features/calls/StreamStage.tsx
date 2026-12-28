// The picture helpers of a call stage (M6; design 4.12): full screen for a watched screen or an
// enlarged camera, and the one watched screen a Canvas share window mounts outside the call. The
// single-watch stage and its default controller are gone; every picture is a tile that takes the
// registry's kept canvas by key (`CallTile.tsx`).

import { useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type ReactNode } from "react";
import { createPortal } from "react-dom";

import type { StreamPeer } from "../../bridge/screenShareBridge";
import { setWindowFullscreen } from "../../bridge/windowChromeBridge";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { setMobileLandscape } from "../../mobile/nativeMetrics";
import { layerStack, useLayer } from "../../shared/ui/overlay/layerStack";
import { useLayerRoot } from "../../shared/ui/overlay/useLayerRoot";
import { anatomyProps } from "../../shared/ui/anatomy";

import { mediaKey } from "../screenShare/watchController";
import { useMediaEntryState } from "../screenShare/useScreenShare";
import { CallTileView } from "./CallTile";
import type { CallTile } from "./callStageModel";

/** Escape leaves full screen only when no layer above it already took the key. */
export function stageEscapeLeavesFullscreen(
  event: Pick<KeyboardEvent, "key" | "defaultPrevented">,
  layersOpen: number,
): boolean {
  return event.key === "Escape" && !event.defaultPrevented && layersOpen === 0;
}

/**
 * Full screen makes the whole window full screen and shows the stage alone (`setWindowFullscreen`,
 * not the element Fullscreen API): the stage moves to a layer of its own above the shell, so no
 * glass or transform of the shell's regions can cut it. On macOS the window stays in its Space, so
 * the page never turns hidden and the call keeps the stream. Escape or a double click leaves it.
 * Where there is no native window (the preview) the stage still covers the page.
 */
function useStageFullscreen(active: boolean) {
  const [fullscreen, setFullscreen] = useState(false);
  const was = useRef(false);

  useEffect(() => {
    if (!fullscreen) return undefined;
    const onKey = (event: KeyboardEvent) => {
      if (!stageEscapeLeavesFullscreen(event, layerStack.layers().length)) return;
      event.preventDefault();
      event.stopPropagation();
      setFullscreen(false);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [fullscreen]);

  useEffect(() => {
    if (fullscreen === was.current) return;
    was.current = fullscreen;
    if (isMobileRuntime()) setMobileLandscape(fullscreen);
    else void setWindowFullscreen(fullscreen);
    if (!fullscreen) {
      // The inline stage has just come back: focus the button that opened this.
      requestAnimationFrame(() =>
        document.querySelector<HTMLElement>('[data-stage-part="fullscreen"]')?.focus(),
      );
    }
  }, [fullscreen]);

  // A stage that goes away (the watch ended, the route changed) leaves full screen with it.
  useEffect(() => {
    if (!active && fullscreen) setFullscreen(false);
  }, [active, fullscreen]);
  useEffect(
    () => () => {
      if (was.current) {
        if (isMobileRuntime()) setMobileLandscape(false);
        else void setWindowFullscreen(false);
      }
    },
    [],
  );

  return { fullscreen, toggle: () => setFullscreen((current) => !current),
    close: () => setFullscreen(false) };
}

/**
 * A stage that goes full screen (a watched stream, an enlarged camera): `useStageFullscreen`, and
 * `present`, which moves what it is given into the full screen layer while full screen lasts (a
 * phone's sheet, with Escape and Back), keeping Tab among its buttons.
 */
export function useFullscreenStage(active: boolean) {
  const { fullscreen, toggle, close } = useStageFullscreen(active);
  const layer = useLayerRoot("sheet");
  const stageRef = useRef<HTMLDivElement>(null);
  useLayer(isMobileRuntime() && fullscreen, { kind: "sheet", modal: true,
    element: () => stageRef.current,
    onDismiss: close, returnFocus: true });

  const present = (content: ReactNode): ReactNode => {
    if (!fullscreen || layer === null) return content;
    return createPortal(
      <div ref={stageRef} {...anatomyProps("div", {
          "data-scope": "stream-stage",
          "data-part": "fullscreen-layer",
          "tabIndex": -1,
          "onKeyDown": (event: ReactKeyboardEvent<HTMLDivElement>) =>
            trapTab(event, stageRef.current),
        })} >
        {content}
      </div>,
      layer,
    );
  };
  return { fullscreen, toggle, present };
}

/** Tab stays among the stage's own buttons while it covers the window. */
function trapTab(event: ReactKeyboardEvent<HTMLElement>, layer: HTMLElement | null): void {
  if (event.key !== "Tab" || layer === null) return;
  const stops = [...layer.querySelectorAll<HTMLElement>("button:not([aria-disabled='true'])")];
  if (stops.length === 0) {
    event.preventDefault();
    return;
  }
  const first = stops[0];
  const last = stops[stops.length - 1];
  if (event.shiftKey && (document.activeElement === first || document.activeElement === layer)) {
    event.preventDefault();
    last?.focus();
  } else if (!event.shiftKey && document.activeElement === last) {
    event.preventDefault();
    first?.focus();
  }
}

/**
 * One watched screen outside the call, for a Canvas share window: the same tile the stage draws,
 * taking the registry's canvas by key and holding its video while it shows (`CallTileView`). The
 * host asks the registry for the watch (`WorkspaceVoiceContent.tsx`).
 */
export function WatchedScreenStage({ peer, name, onStopWatching }: {
  peer: StreamPeer; name: string; onStopWatching(): void;
}) {
  const key = mediaKey(peer, "screen");
  const state = useMediaEntryState(peer, "screen");
  const tile: CallTile = {
    id: key,
    kind: "screen",
    key,
    peer,
    personKey: `${peer.accountId}:${peer.deviceId}`,
    accountId: peer.accountId,
    name,
    screen: true,
    state: state.phase === "idle" ? "connecting"
      : state.playing ? "screen-watched" : "connecting",
    session: state.session,
    canvasVersion: state.canvasVersion,
    pinned: false,
    focused: true,
    sound: state.info?.sound === true,
    alternate: false,
    media: key,
    offPage: false,
    orientation: null,
  };
  return <ul className="call-one-grid call-watched-stage" data-call-roster="">
    <CallTileView tile={tile} size="big" onPin={() => undefined}
      onStopWatching={onStopWatching} />
  </ul>;
}
