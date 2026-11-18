import { Maximize2, Minimize2 } from "lucide-react";
import { CloseIcon } from "../../shared/ui/icons/HubIcons";
import {
  useEffect,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";

import { mainEncoding, type StreamInfo, type ViewerNotice } from "../../bridge/screenShareBridge";
import { setWindowFullscreen } from "../../bridge/windowChromeBridge";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { setMobileLandscape } from "../../mobile/nativeMetrics";
import { useLayer } from "../../shared/ui/overlay/layerStack";
import { useI18n } from "../../i18n/I18nProvider";
import { useLayerRoot } from "../../shared/ui/overlay/useLayerRoot";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";

import { LiveBadge } from "../screenShare/LiveBadge";
import { callMediaRuntime } from "./callMediaRuntime";
import { StreamVolumeControl } from "../screenShare/StreamVolume";
import type { StreamHealthCause } from "../screenShare/streamHealth";
import { useWatchHealthCause, useWatchState } from "../screenShare/useScreenShare";
import { watchController, watchStageShown, type WatchController,
  type WatchEnded, type WatchPhase } from "../screenShare/watchController";
import { syncAnatomy, anatomyProps } from "../../shared/ui/anatomy";
import { createKeptElement, type KeptElement } from "./keptElement";

/** The shape of a picture before it is known: what a screen mostly is. */
export const DEFAULT_RATIO = 16 / 9;

/** Each controller's one canvas, kept while its watch (`session`) lasts and released with it. */
const sessionCanvases = new WeakMap<WatchController, KeptElement<number, HTMLCanvasElement>>();

/** The canvas of `session`, made and handed to the decode worker once. */
function sessionCanvas(controller: WatchController, session: number): HTMLCanvasElement {
  let kept = sessionCanvases.get(controller);
  if (kept === undefined) {
    const canvases = createKeptElement((watch: number) => {
      const canvas = document.createElement("canvas");
      canvas.setAttribute("data-scope", "stream-stage");
      canvas.setAttribute("data-part", "canvas");
      syncAnatomy(canvas);
      controller.attachCanvas(canvas, watch);
      return canvas;
    }, (canvas) => canvas.remove());
    // A watch that ended (or gave way to the next) lets its canvas go: the worker draws to the next.
    controller.subscribe(() => {
      const state = controller.getState();
      canvases.keepOnly(state.phase === "idle" ? null : state.session);
    });
    sessionCanvases.set(controller, canvases);
    kept = canvases;
  }
  return kept.take(session);
}

/**
 * The canvas the decode worker draws to. A canvas element can be handed to a worker once, so each
 * watch (`session`) has one element, made the first time it shows and kept for the watch: a host
 * that mounts anew (the picture enlarged, gone full screen and back) takes that same element, and
 * the picture never stalls for it. Decoded frames never reach the page, so a re-render, a look
 * switch or a move to full screen neither stalls the video nor is stalled by it.
 */
export function StreamCanvas({ session, label, controller = watchController }: {
  session: number; label: string; controller?: WatchController;
}) {
  const hostRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const host = hostRef.current;
    if (host === null) return undefined;
    const canvas = sessionCanvas(controller, session);
    host.append(canvas);
    return () => {
      if (canvas.parentElement === host) canvas.remove();
    };
  }, [session, controller]);
  return (
    <div ref={hostRef} {...anatomyProps("div", {
        "data-scope": "stream-stage",
        "data-part": "canvas-host",
        "role": "img",
        "aria-label": label,
      })} />
  );
}

export interface StreamStageViewProps {
  /** Whose screen it is. */
  name: string;
  phase: WatchPhase;
  /** A picture was drawn. */
  playing: boolean;
  info: StreamInfo | null;
  notice: ViewerNotice | null;
  /** How the stream is doing, shown by the LIVE badge's dot. */
  healthCause?: StreamHealthCause | null;
  ended: WatchEnded | null;
  fullscreen: boolean;
  /** The canvas host, once there is a watch to draw to. */
  canvas: ReactNode;
  /** The stream volume control, shown while the stream has sound. */
  volume: ReactNode;
  onToggleFullscreen(): void;
  onStop(): void;
  onDismissEnded(): void;
}

/**
 * The stream stage (T13, SS5; `docs/design/screen-share.md`, "Watching"), presentational: the
 * picture in focus with the sharer's name and LIVE badge and the stream's size, a spinner until
 * the first picture, "Reconnecting to the stream..." and "Poor connection: catching up" as they
 * happen, the stream volume while the stream has sound (SS7), and Full screen and Stop watching.
 * When the watch ended, the reason takes the place of the picture, in plain words, with Close.
 * Double-clicking the picture toggles full screen.
 */
export function StreamStageView({
  name,
  phase,
  playing,
  info,
  notice,
  healthCause = null,
  ended,
  fullscreen,
  canvas,
  volume,
  onToggleFullscreen,
  onStop,
  onDismissEnded,
}: StreamStageViewProps) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const state = ended !== null ? "ended" : playing ? "playing" : "connecting";
    const shownEncoding = info === null ? null : mainEncoding(info);
return (
    <section {...anatomyProps("section", {
        "data-scope": "stream-stage",
        "data-part": "root",
        "data-state": state,
        "data-fullscreen": fullscreen ? "" : undefined,
        "aria-label": text.stageLabel(name),
      })} >
      <div {...anatomyProps("div", {
        "data-scope": "stream-stage",
        "data-part": "viewport",
        "onDoubleClick": state === "playing" || fullscreen ? onToggleFullscreen : undefined,
      })} >
        {phase === "watching" && ended === null && canvas}
        {state === "connecting" && (
          <p {...anatomyProps("p", {
        "data-scope": "stream-stage",
        "data-part": "connecting",
        "role": "status",
      })} >
            <HubSpinner size={24} />
            <span>{notice !== null ? text.viewerNotice(notice) : text.connecting}</span>
          </p>
        )}
        {ended !== null && (
          <div {...anatomyProps("div", {
        "data-scope": "stream-stage",
        "data-part": "ended",
        "role": "status",
      })} >
            <p {...anatomyProps("p", {
        "data-scope": "stream-stage",
        "data-part": "ended-text",
      })} >
              {text.watchEnded(ended.reason)}
            </p>
            <HubButton variant="secondary" size="sm" onClick={onDismissEnded}>
              {text.dismissEnded}
            </HubButton>
          </div>
        )}
      </div>
      <div {...anatomyProps("div", {
        "data-scope": "stream-stage",
        "data-part": "top",
      })} >
        {ended === null && (
          <LiveBadge name={name} mode="static" size="md" healthCause={healthCause} />
        )}
        <span {...anatomyProps("span", {
        "data-scope": "stream-stage",
        "data-part": "name",
        "data-truncate": "",
        "data-user-text": "",
      })} >
          {name}
        </span>
        {shownEncoding !== null && ended === null && (
          <span {...anatomyProps("span", {
        "data-scope": "stream-stage",
        "data-part": "meta",
        "data-numeric": "",
      })} >
            {text.stageMeta(shownEncoding.width, shownEncoding.height, shownEncoding.fps)}
          </span>
        )}
      </div>
      {notice !== null && state === "playing" && (
        <p {...anatomyProps("p", {
        "data-scope": "stream-stage",
        "data-part": "notice",
        "role": "status",
      })} >
          {text.viewerNotice(notice)}
        </p>
      )}
      {ended === null && (
        <div {...anatomyProps("div", {
        "data-scope": "stream-stage",
        "data-part": "bar",
        "role": "group",
        "aria-label": text.stageLabel(name),
      })} >
          {info?.sound === true && volume}
          <StageFullscreenButton fullscreen={fullscreen} onToggle={onToggleFullscreen} />
          {isMobileRuntime() ? <HubIconButton
            data-stage-part="stop" label={text.stopWatchingLabel(name)}
            icon={<CloseIcon size={20} aria-hidden="true" />} onClick={onStop}
          /> : (
          <HubButton
            variant="secondary"
            size="sm"
            icon={<CloseIcon size={16} aria-hidden="true" />}
            data-stage-part="stop"
            aria-label={text.stopWatchingLabel(name)}
            onClick={onStop}
          >
            {text.stopWatching}
          </HubButton>
          )}
        </div>
      )}
    </section>
  );
}

/** Full screen and back: the one button a watched stream and an enlarged camera share. */
export function StageFullscreenButton({ fullscreen, onToggle }: {
  fullscreen: boolean; onToggle(): void;
}) {
  const text = useI18n().messages.screenShare;
  return (
    <HubIconButton
      data-stage-part="fullscreen"
      label={fullscreen ? text.exitFullScreen : text.fullScreen}
      pressed={fullscreen}
      icon={fullscreen ? <Minimize2 size={18} /> : <Maximize2 size={18} />}
      onClick={onToggle}
    />
  );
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
      if (event.key !== "Escape") return;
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
          onKeyDown: (event: ReactKeyboardEvent<HTMLDivElement>) =>
            trapTab(event, stageRef.current),
        })} >
        {content}
      </div>,
      layer,
    );
  };
  return { fullscreen, toggle, present };
}

/**
 * The stream stage on the real app: it holds the video on while it shows (`holdStage`: ten seconds
 * without a stage, and the sharer stops sending), brings the canvas of the watch, and on Stop
 * watching or Close returns the call to its cameras. `name` is the sharer's name as the host names
 * them. It shows while a watch runs and while the reason the last one ended stays; nothing
 * otherwise.
 */
export function StreamStage({ name }: { name: string }) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const watch = useWatchState();
  const healthCause = useWatchHealthCause();
  const shown = watchStageShown(watch);
  const { fullscreen, toggle, present } = useFullscreenStage(shown);

  useEffect(() => (shown ? watchController.holdStage() : undefined), [shown]);

  if (!shown) return null;
  // The frame fits the stage to the picture's shape, so a wide window has no bars above and below.
  const shownEncoding = watch.info === null ? null : mainEncoding(watch.info);
  const picture = watch.size ?? (shownEncoding === null ? null : shownEncoding);
  const ratio = picture === null ? DEFAULT_RATIO : picture.width / picture.height;
  const view = (
    <StreamStageView
      name={name}
      phase={watch.phase}
      playing={watch.playing}
      info={watch.info}
      notice={watch.notice}
      healthCause={healthCause}
      ended={watch.ended}
      fullscreen={fullscreen}
      canvas={<StreamCanvas session={watch.session} label={text.viewportLabel(name)} />}
      volume={<StreamVolumeControl />}
      onToggleFullscreen={toggle}
      onStop={() => void callMediaRuntime.showCameras()}
      onDismissEnded={() => void callMediaRuntime.showCameras()}
    />
  );
  const frame = (
    <div {...anatomyProps("div", {
        "data-scope": "stream-frame",
        "data-part": "root",
        "style": { "--stream-ratio": ratio } as CSSProperties,
      })} >
      {view}
    </div>
  );
  return present(frame);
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
