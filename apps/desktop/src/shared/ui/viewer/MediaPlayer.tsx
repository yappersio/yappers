// The audio and video player: the file plays from its object URL in a bare
// media element (no `controls`, so nothing native draws), and the controls
// are the app's own: play and pause, a seek bar, the time, mute and volume
// and, for video, full screen. Space or K plays and pauses, the arrows seek
// and change the volume, M mutes and F enters full screen while the stage has
// focus. Video controls fade away while it plays and the pointer rests.
// Full screen uses the browser's Fullscreen API on the stage; where that is
// missing or refused, the viewer's own window fills the screen instead
// (`filled`).

import { FileMusic, Maximize2, Minimize2, Pause, Play, Volume1, Volume2, VolumeX } from "lucide-react";
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactElement,
  type RefObject,
  type PointerEvent,
} from "react";

import { useI18n } from "../../../i18n/I18nProvider";
import { HubIconButton } from "../primitive/HubButton";
import { HubSlider } from "../primitive/HubSlider";
import { FileNameText } from "./FileNameText";
import {
  formatClock,
  hasDuration,
  seekTarget,
  stepVolume,
  volumeGlyph,
  type VolumeGlyph,
} from "./mediaModel";
import { onStopAttachmentPlayback } from "./attachmentPlayback";
import { useFocusWhenIdle } from "./useFocusWhenIdle";
import { isMobileRuntime } from "../../platform/mobileRuntime";
import { setMobileLandscape } from "../../../mobile/nativeMetrics";
import { useLayer } from "../overlay/layerStack";
import { useAppearance } from "../../theme/useAppearance";

export interface MediaPlayerProps {
  kind: "audio" | "video";
  url: string;
  fileName: string;
  /** The media cannot be decoded (a codec this webview lacks). */
  onFailed(): void;
  /** The viewer's window already fills the screen (full screen fell back to it). */
  filled: boolean;
  /** Fill or restore the viewer's window, where the Fullscreen API is not available. */
  onFill(filled: boolean): void;
  /** Inline media leaves the reader's focus in the conversation. */
  focusOnMount?: boolean;
  /** Only set after the reader explicitly presses Play. */
  startPlaying?: boolean;
  /** The media began to play, or paused or ended. */
  onPlaying?(playing: boolean): void;
  onDismiss?(): void;
}

interface MediaSnapshot {
  playing: boolean;
  time: number;
  duration: number;
  volume: number;
  muted: boolean;
}

const INITIAL: MediaSnapshot = { playing: false, time: 0, duration: Number.NaN, volume: 1, muted: false };
const SEEK_SECONDS = 5;
const VOLUME_STEP = 0.05;
/** Video controls fade after the pointer has rested this long while it plays. */
const IDLE_MS = 2_400;

/** The volume the user last chose, kept for the session so the next file starts there. */
const session = { volume: 1, muted: false };

function read(media: HTMLMediaElement): MediaSnapshot {
  return {
    playing: !media.paused && !media.ended,
    time: media.currentTime,
    duration: media.duration,
    volume: media.volume,
    muted: media.muted,
  };
}

function same(a: MediaSnapshot, b: MediaSnapshot): boolean {
  return (
    a.playing === b.playing &&
    a.time === b.time &&
    Object.is(a.duration, b.duration) &&
    a.volume === b.volume &&
    a.muted === b.muted
  );
}

const MEDIA_EVENTS = [
  "play",
  "pause",
  "ended",
  "timeupdate",
  "durationchange",
  "loadedmetadata",
  "volumechange",
  "seeked",
] as const;

/**
 * The element's state as React state, re-read on the media events; a decode error is reported once.
 * The media pauses when its view goes and when the app's attachments must fall silent.
 */
export function useMediaSnapshot(
  media: RefObject<HTMLMediaElement | null>, onFailed: () => void, onPlaying?: (playing: boolean) => void,
): MediaSnapshot {
  const [snapshot, setSnapshot] = useState<MediaSnapshot>(INITIAL);
  const failed = useRef(onFailed);
  failed.current = onFailed;
  const playingNow = useRef(onPlaying);
  playingNow.current = onPlaying;
  useEffect(() => {
    const element = media.current;
    if (element === null) return undefined;
    element.volume = session.volume;
    element.muted = session.muted;
    const sync = () => {
      const next = read(element);
      setSnapshot((previous) => (same(previous, next) ? previous : next));
    };
    const remember = () => {
      session.volume = element.volume;
      session.muted = element.muted;
    };
    const fail = () => failed.current();
    const played = () => playingNow.current?.(true);
    const paused = () => playingNow.current?.(false);
    const stopFollowing = onStopAttachmentPlayback(() => element.pause());
    for (const name of MEDIA_EVENTS) element.addEventListener(name, sync);
    element.addEventListener("volumechange", remember);
    element.addEventListener("error", fail);
    element.addEventListener("play", played);
    element.addEventListener("pause", paused);
    sync();
    return () => {
      stopFollowing();
      element.removeEventListener("play", played);
      element.removeEventListener("pause", paused);
      element.pause();
      for (const name of MEDIA_EVENTS) element.removeEventListener(name, sync);
      element.removeEventListener("volumechange", remember);
      element.removeEventListener("error", fail);
    };
  }, [media]);
  return snapshot;
}

const VOLUME_ICONS: Readonly<Record<VolumeGlyph, ReactElement>> = {
  muted: <VolumeX aria-hidden="true" />,
  low: <Volume1 aria-hidden="true" />,
  high: <Volume2 aria-hidden="true" />,
};

export function MediaPlayer({ kind, url, fileName, onFailed, filled, onFill, focusOnMount = true,
  startPlaying = false, onPlaying, onDismiss }: MediaPlayerProps) {
  const { messages } = useI18n();
  const text = messages.viewer.player;
  const stageRef = useRef<HTMLDivElement | null>(null);
  const mediaRef = useRef<HTMLMediaElement | null>(null);
  const snapshot = useMediaSnapshot(mediaRef, onFailed, onPlaying);
  useFocusWhenIdle(stageRef, focusOnMount);
  const [fullscreen, setFullscreen] = useState(false);
  const [idle, setIdle] = useState(false);
  const idleTimer = useRef<number | null>(null);
  const { playing, time, duration, volume, muted } = snapshot;
  const video = kind === "video";
  const expanded = fullscreen || filled;
  const mobile = isMobileRuntime();
  const { reduced } = useAppearance();
  const swipe = useRef<{ id: number; x: number; y: number; time: number; distance: number } | null>(null);
  const suppressClick = useRef(0);
  useLayer(mobile && video && filled, { kind: "inspector", modal: false, dismissOnOutsidePress: false,
    element: () => stageRef.current, onDismiss: () => onFill(false), returnFocus: false });
  useEffect(() => {
    if (!mobile || !video || !expanded) return;
    setMobileLandscape(true);
    return () => setMobileLandscape(false);
  }, [mobile, video, expanded]);

  function swipeStart(event: PointerEvent<HTMLDivElement>) {
    if (!mobile || !onDismiss || !video || event.pointerType === "mouse") return;
    if (!event.isPrimary) { swipe.current = null; event.currentTarget.style.removeProperty("transform"); event.currentTarget.style.removeProperty("opacity"); return; }
    if (event.target instanceof Element && event.target.closest('button, [role="slider"], input, a')) return;
    swipe.current = { id: event.pointerId, x: event.clientX, y: event.clientY, time: performance.now(), distance: 0 };
    event.currentTarget.removeAttribute("data-settling");
  }
  function swipeMove(event: PointerEvent<HTMLDivElement>) {
    wake();
    const current = swipe.current;
    if (!current || current.id !== event.pointerId) return;
    const x = event.clientX - current.x, y = event.clientY - current.y;
    if (Math.abs(x) > 12 && Math.abs(x) > Math.abs(y)) {
      swipe.current = null;
      event.currentTarget.style.removeProperty("transform"); event.currentTarget.style.removeProperty("opacity");
      if (event.currentTarget.hasPointerCapture(event.pointerId)) event.currentTarget.releasePointerCapture(event.pointerId);
      return;
    }
    current.distance = Math.max(0, y);
    if (y > 10) {
      if (!event.currentTarget.hasPointerCapture(event.pointerId)) event.currentTarget.setPointerCapture(event.pointerId);
      suppressClick.current = performance.now() + 800;
      event.currentTarget.style.transform = `translate3d(0,${y}px,0)`;
      event.currentTarget.style.opacity = `${Math.max(0.35, 1 - y / Math.max(1, event.currentTarget.clientHeight))}`;
    } else { event.currentTarget.style.removeProperty("transform"); event.currentTarget.style.removeProperty("opacity"); }
  }
  function swipeEnd(event: PointerEvent<HTMLDivElement>) {
    const current = swipe.current;
    if (!current || current.id !== event.pointerId) return;
    swipe.current = null;
    if (event.currentTarget.hasPointerCapture(event.pointerId)) event.currentTarget.releasePointerCapture(event.pointerId);
    const duration = Math.max(1, performance.now() - current.time);
    if (!reduced.motion) event.currentTarget.setAttribute("data-settling", "");
    event.currentTarget.style.removeProperty("transform"); event.currentTarget.style.removeProperty("opacity");
    if (event.type === "pointerup" && (current.distance > 120 || (current.distance > 48 && current.distance / duration > 0.6))) {
      if (filled) onFill(false); else onDismiss?.();
    }
  }

  useEffect(() => {
    if (startPlaying) void mediaRef.current?.play().catch(() => undefined);
  }, [startPlaying]);

  useEffect(() => {
    const onChange = () => setFullscreen(document.fullscreenElement === stageRef.current);
    document.addEventListener("fullscreenchange", onChange);
    return () => document.removeEventListener("fullscreenchange", onChange);
  }, []);

  /** The controls show, and fade again after a rest while a video plays. */
  const wake = useCallback(() => {
    setIdle(false);
    if (idleTimer.current !== null) window.clearTimeout(idleTimer.current);
    idleTimer.current = video && playing ? window.setTimeout(() => setIdle(true), IDLE_MS) : null;
  }, [playing, video]);

  useEffect(() => {
    wake();
    return () => {
      if (idleTimer.current !== null) window.clearTimeout(idleTimer.current);
    };
  }, [wake]);

  const togglePlay = useCallback(() => {
    const media = mediaRef.current;
    if (media === null) return;
    if (media.paused || media.ended) void media.play().catch(() => undefined);
    else media.pause();
  }, []);

  const toggleMute = useCallback(() => {
    const media = mediaRef.current;
    if (media === null) return;
    if (media.muted || media.volume === 0) {
      media.muted = false;
      if (media.volume === 0) media.volume = 0.5;
    } else {
      media.muted = true;
    }
  }, []);

  const seek = useCallback((seconds: number) => {
    const media = mediaRef.current;
    if (media !== null) media.currentTime = seconds;
  }, []);

  const toggleFullscreen = useCallback(async () => {
    const stage = stageRef.current;
    if (stage === null) return;
    if (mobile) { onFill(!filled); return; }
    if (document.fullscreenElement === stage) {
      await document.exitFullscreen().catch(() => undefined);
      return;
    }
    if (filled) {
      onFill(false);
      return;
    }
    try {
      if (!document.fullscreenEnabled) throw new Error("Fullscreen API unavailable");
      await stage.requestFullscreen();
    } catch {
      onFill(true);
    }
  }, [filled, mobile, onFill]);

  function handleKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (event.target !== event.currentTarget || event.ctrlKey || event.metaKey || event.altKey) return;
    const media = mediaRef.current;
    if (media === null) return;
    switch (event.key) {
      case "Escape":
        if (!mobile || !filled) return;
        onFill(false);
        break;
      case " ":
      case "k":
      case "K":
        togglePlay();
        break;
      case "ArrowLeft":
        seek(seekTarget(media.currentTime, -SEEK_SECONDS, media.duration));
        break;
      case "ArrowRight":
        seek(seekTarget(media.currentTime, SEEK_SECONDS, media.duration));
        break;
      case "ArrowUp":
        media.muted = false;
        media.volume = stepVolume(media.volume, VOLUME_STEP);
        break;
      case "ArrowDown":
        media.volume = stepVolume(media.volume, -VOLUME_STEP);
        break;
      case "Home":
        seek(0);
        break;
      case "End":
        if (hasDuration(media.duration)) seek(media.duration);
        break;
      case "m":
      case "M":
        toggleMute();
        break;
      case "f":
      case "F":
        if (!video) return;
        void toggleFullscreen();
        break;
      default:
        return;
    }
    event.preventDefault();
  }

  const known = hasDuration(duration);
  const level = muted ? 0 : Math.round(volume * 100);
  const total = formatClock(duration);

  return (
    <div data-scope="viewer-player" data-part="root" data-kind={kind}
      className="hub-has-scope hub-scope-viewer-player hub-has-part hub-part-root"
    >
      <div
        ref={stageRef}
        data-scope="viewer-player"
        data-part="stage"
        role="group"
        aria-label={video ? text.videoLabel(fileName) : text.audioLabel(fileName)}
        tabIndex={0}
        data-playing={playing ? "" : undefined}
        data-idle={idle ? "" : undefined}
        data-expanded={expanded ? "" : undefined}
        onPointerDown={swipeStart}
        onPointerMove={swipeMove}
        onPointerUp={swipeEnd}
        onPointerCancel={swipeEnd}
        onLostPointerCapture={swipeEnd}
        onClickCapture={(event) => { if (performance.now() < suppressClick.current) { event.preventDefault(); event.stopPropagation(); } }}
        onFocus={wake}
        onKeyDown={handleKeyDown}
        className="hub-has-scope hub-scope-viewer-player hub-has-part hub-part-stage"
      >
        {video ? (
          <video
            ref={mediaRef as RefObject<HTMLVideoElement | null>}
            data-scope="viewer-player"
            data-part="video"
            src={url}
            playsInline
            preload="auto"
            disablePictureInPicture
            onClick={togglePlay}
            onDoubleClick={() => void toggleFullscreen()}
            className="hub-has-scope hub-scope-viewer-player hub-has-part hub-part-video"
          />
        ) : (
          <>
            <audio ref={mediaRef as RefObject<HTMLAudioElement | null>} src={url} preload="metadata" />
            <div data-scope="viewer-player" data-part="cover" data-playing={playing ? "" : undefined}
              className="hub-has-scope hub-scope-viewer-player hub-has-part hub-part-cover"
            >
              <span data-scope="viewer-player" data-part="disc" aria-hidden="true"
                className="hub-has-scope hub-scope-viewer-player hub-has-part hub-part-disc"
              >
                <FileMusic focusable={false} />
              </span>
              <span data-scope="viewer-player" data-part="title" data-type="body"
                className="hub-has-scope hub-scope-viewer-player hub-has-part hub-part-title"
              >
                <FileNameText name={fileName} />
              </span>
            </div>
          </>
        )}
        <div data-scope="viewer-player" data-part="controls" role="group"
          className="hub-has-scope hub-scope-viewer-player hub-has-part hub-part-controls"
        >
          <HubIconButton
            label={playing ? text.pause : text.play}
            size="md"
            icon={playing ? <Pause aria-hidden="true" /> : <Play aria-hidden="true" />}
            onClick={togglePlay}
          />
          <span data-scope="viewer-player" data-part="time" data-type="meta" data-numeric=""
            className="hub-has-scope hub-scope-viewer-player hub-has-part hub-part-time"
          >
            {formatClock(time)}
          </span>
          <span data-scope="viewer-player" data-part="seek"
            className="hub-has-scope hub-scope-viewer-player hub-has-part hub-part-seek"
          >
            <HubSlider
              label={text.seek}
              value={known ? Math.min(time, duration) : 0}
              min={0}
              max={known ? duration : 1}
              step={0.25}
              disabled={!known}
              format={(value) => text.position(formatClock(value), total)}
              onValueChange={seek}
            />
          </span>
          <span data-scope="viewer-player" data-part="time" data-type="meta" data-numeric=""
            className="hub-has-scope hub-scope-viewer-player hub-has-part hub-part-time"
          >
            {total}
          </span>
          <HubIconButton
            label={muted || volume === 0 ? text.unmute : text.mute}
            size="md"
            icon={VOLUME_ICONS[volumeGlyph(volume, muted)]}
            onClick={toggleMute}
          />
          {/* Phones have hardware volume keys, and iOS WebKit ignores `volume`: mute only (#6). */}
          {!mobile && <span data-scope="viewer-player" data-part="volume"
            className="hub-has-scope hub-scope-viewer-player hub-has-part hub-part-volume"
          >
            <HubSlider
              label={text.volume}
              value={level}
              min={0}
              max={100}
              step={1}
              format={(value) => `${value}%`}
              onValueChange={(value) => {
                const media = mediaRef.current;
                if (media === null) return;
                media.volume = value / 100;
                media.muted = value === 0;
              }}
            />
          </span>}
          {video && (
            <HubIconButton
              label={expanded ? text.exitFullscreen : text.fullscreen}
              size="md"
              icon={expanded ? <Minimize2 aria-hidden="true" /> : <Maximize2 aria-hidden="true" />}
              onClick={() => void toggleFullscreen()}
            />
          )}
        </div>
      </div>
    </div>
  );
}
