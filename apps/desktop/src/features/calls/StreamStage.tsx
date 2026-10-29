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

import type { StreamInfo, ViewerNotice } from "../../bridge/screenShareBridge";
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
import { useWatchState } from "../screenShare/useScreenShare";
import { watchController, watchStageShown, type WatchController,
  type WatchEnded, type WatchPhase } from "../screenShare/watchController";
import { syncAnatomy, anatomyProps } from "../../shared/ui/anatomy";

/** The shape of a picture before it is known: what a screen mostly is. */
const DEFAULT_RATIO = 16 / 9;

export function StreamCanvas({ session, label, controller = watchController }: {
  session: number; label: string; controller?: WatchController;
}) {
  const hostRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const host = hostRef.current;
    if (host === null) return undefined;
    const canvas = document.createElement("canvas");
    canvas.setAttribute("data-scope", "stream-stage");
    canvas.setAttribute("data-part", "canvas");
    syncAnatomy(canvas);
    host.append(canvas);
    controller.attachCanvas(canvas, session);
    return () => canvas.remove();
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

export function StreamStageView({
  name,
  phase,
  playing,
  info,
  notice,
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
        {ended === null && <LiveBadge name={name} mode="static" size="md" />}
        <span {...anatomyProps("span", {
        "data-scope": "stream-stage",
        "data-part": "name",
        "data-truncate": "",
        "data-user-text": "",
      })} >
          {name}
        </span>
        {info !== null && ended === null && (
          <span {...anatomyProps("span", {
        "data-scope": "stream-stage",
        "data-part": "meta",
        "data-numeric": "",
      })} >
            {text.stageMeta(info.width, info.height, info.fps)}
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
          {info?.audio === true && volume}
          <HubIconButton
            data-stage-part="fullscreen"
            label={fullscreen ? text.exitFullScreen : text.fullScreen}
            pressed={fullscreen}
            icon={fullscreen ? <Minimize2 size={18} /> : <Maximize2 size={18} />}
            onClick={onToggleFullscreen}
          />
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

export function StreamStage({ name }: { name: string }) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const watch = useWatchState();
  const layer = useLayerRoot("sheet");
  const shown = watchStageShown(watch);
  const { fullscreen, toggle, close } = useStageFullscreen(shown);
  const stageRef = useRef<HTMLDivElement>(null);
  useLayer(isMobileRuntime() && fullscreen, { kind: "sheet", modal: true,
    element: () => stageRef.current,
    onDismiss: close, returnFocus: true });

  useEffect(() => (shown ? watchController.holdStage() : undefined), [shown]);

  useEffect(() => {
    if (fullscreen) stageRef.current?.focus();
  }, [fullscreen]);

  if (!shown) return null;
  // The frame fits the stage to the picture's shape, so a wide window has no bars above and below.
  const picture = watch.size ?? watch.info;
  const ratio = picture === null ? DEFAULT_RATIO : picture.width / picture.height;
  const view = (
    <StreamStageView
      name={name}
      phase={watch.phase}
      playing={watch.playing}
      info={watch.info}
      notice={watch.notice}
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
  if (!fullscreen || layer === null) return frame;
  return createPortal(
    <div ref={stageRef} {...anatomyProps("div", {
        "data-scope": "stream-stage",
        "data-part": "fullscreen-layer",
        "tabIndex": -1,
        onKeyDown: (event: ReactKeyboardEvent<HTMLDivElement>) => trapTab(event, stageRef.current),
      })} >
      {frame}
    </div>,
    layer,
  );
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
