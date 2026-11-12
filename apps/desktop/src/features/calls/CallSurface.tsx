import { useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { useI18n } from "../../i18n/I18nProvider";
import { StreamStage } from "./StreamStage";
import { useCamera } from "./cameraHooks";
import { useWatchState } from "../screenShare/useScreenShare";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import type { VoiceTileModel } from "../scopedSpaces/voiceStageModel";
import type { VoiceTileVideo } from "../scopedSpaces/ScopedVoiceTile";
import { useCallMedia, useCallMediaStage } from "./useCallMedia";
import { callMediaRuntime } from "./callMediaRuntime";
import type { CameraWatch } from "./callMediaModel";
import { useCallStrip, type CallStripModel } from "./useCallStrip";
import { CallSummary } from "./CallStrip";
import { CALL_GRID_MAX, callColumns, callLayout, callOneToOne } from "./callPeopleModel";
import { CallCompactFace, CallFocusAvatar, CallFocusCard, CallParticipant } from "./CallParticipant";
import { CallStageBar } from "./CallStageBar";
import { useCallChatOpen } from "./callPresentation";
import { PeerCameraPicture, SelfCameraControls, SelfCameraPicture } from "./CameraViews";
import { useDmCallSpeakers } from "../messages/calls/useDmCallSpeakers";
import "./call-media.css";

/**
 * How long a collapsing stage stays mounted: no time without motion (the app's setting or the
 * system's), else just past the 180 ms slide out, for a collapse whose `transitionend` never
 * comes (one before the opening frame ran). `transitionend` unmounts it sooner.
 */
export function stageUnmountDelay(appMotion: string | undefined, systemReduced: boolean) {
  return appMotion === "reduced" || systemReduced ? 0 : 250;
}

export interface CallSurfaceProps {
  /** The Canvas call panel keeps the stage mounted while its call runs, even when hidden. */
  forceExpanded?: boolean;
  /** The Canvas panel header is the place line; the classic call place bar is not repeated. */
  showPlaceBar?: boolean;
  /** The Canvas panel already shows the chat; the stage's "show chat" key would do nothing. */
  showChatToggle?: boolean;
  /** A panel too small for the grid shows one row of faces instead. */
  compact?: boolean;
  /** The Canvas panel is hidden or compact: the call's Escape shortcut must not consume it. */
  escapeDisabled?: boolean;
}

export function CallSurface({ forceExpanded = false, showPlaceBar = true,
  showChatToggle = true, compact = false, escapeDisabled = false }: CallSurfaceProps = {}) {
  const model = useCallStrip(), expanded = model !== null && (forceExpanded || model.expanded);
  const chatOpen = useCallChatOpen(model?.key ?? "");
  const [open, setOpen] = useState(false), [mounted, setMounted] = useState(expanded);
  useEffect(() => {
    if (expanded) setMounted(true);
    const wait = expanded ? null : stageUnmountDelay(document.documentElement.dataset.hubMotion,
      matchMedia("(prefers-reduced-motion: reduce)").matches);
    const timer = wait === null ? null : setTimeout(() => setMounted(false), wait);
    const frame = requestAnimationFrame(() => setOpen(expanded));
    return () => { cancelAnimationFrame(frame); if (timer !== null) clearTimeout(timer); };
  }, [expanded]);
  useCallMediaStage(model?.key ?? null, expanded);
  return model && <>
    {showPlaceBar && !isMobileRuntime() && <CallPlaceBar model={model} />}
    <div className="call-expansion" data-call-expansion="" data-expanded={open}
      data-chat={chatOpen ? "open" : "closed"}
      inert={!expanded || undefined} aria-hidden={!expanded || undefined}
      onTransitionEnd={event => {
        if (!expanded && event.target === event.currentTarget.firstElementChild) setMounted(false);
      }}>
      <div className="call-expansion-inner">{mounted && <CallStage model={model} compact={compact}
        showChatToggle={showChatToggle} escapeDisabled={escapeDisabled} />}</div>
    </div>
  </>;
}

/**
 * The call's own row in its own place (0.0.1 test #140): the conversation, the group chat or the
 * voice channel already says whose call it is, so the row shows the people, the state and the
 * time, and expands or collapses the stage under it. Collapsed, it is the place's compact way
 * back into the call; the strip over other pages never shows here.
 */
function CallPlaceBar({ model }: { model: CallStripModel }) {
  return <div className="call-place-bar" data-call-place="" data-expanded={model.expanded}>
    <CallSummary model={model} named={false} />
  </div>;
}

/**
 * Escape returns an enlarged picture to the grid, unless an open layer (a menu, a dialog; the
 * layer stack takes the key first) or a field holds it.
 */
function useEscapeTo(active: boolean, back: () => void) {
  const latest = useRef(back);
  latest.current = back;
  useEffect(() => {
    if (!active) return undefined;
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      const target = event.target as HTMLElement | null;
      if (target?.closest("input, textarea, select, [contenteditable='true']")) return;
      event.preventDefault();
      latest.current();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [active]);
}

/**
 * The call's stage: one shared surface for a direct call, a group and a Space voice channel. A
 * direct call gives the other person the stage and this device a small draggable picture in a
 * corner, which a tap swaps with the big one. Every other call is a grid that counts its people
 * into one, two, two by two or three by three cells and scrolls past nine; a pressed card becomes
 * the big slot with the others in a strip, and a watched screen takes that slot. The bar floats
 * over the picture and sleeps when nothing happens.
 */
function CallStage({ model, compact, showChatToggle, escapeDisabled }: {
  model: CallStripModel; compact: boolean; showChatToggle: boolean; escapeDisabled: boolean;
}) {
  const state = useCallMedia(), camera = useCamera(), watch = useWatchState();
  const dm = useDmCallSpeakers(model.scope.kind === "dm" ? model.scope.callId : "");
  const { messages } = useI18n(), mobile = isMobileRuntime();
  const [focus, setFocus] = useState<string | null>(null);
  const [swapped, setSwapped] = useState(false);
  const screen = state.mode === "screen";
  const layout = useMemo(() => callLayout(model.people, state.cameras, camera.on,
    screen ? null : focus), [model.people, state.cameras, camera.on, screen, focus]);
  const oneToOne = callOneToOne(model.people.length, screen);
  const watchedName = model.people.find(person =>
    person.accountId === watch.sharer?.accountId)?.name;
  const focused = layout.focused !== null || screen;
  useEscapeTo(!escapeDisabled && (focused || (oneToOne && swapped)), () => {
    if (screen) callMediaRuntime.showCameras();
    else if (oneToOne) setSwapped(false);
    else setFocus(null);
  });
  const surface = useRef<HTMLDivElement>(null);
  useFlip(surface, `${model.key}:${screen}:${focus ?? ""}:${swapped}:${model.people.length}`);
  const video = (person: VoiceTileModel, enlarged: boolean): VoiceTileVideo | undefined => {
    const watched = layout.watching.get(person.key);
    if (!watched && !(person.isLocal && camera.on)) return undefined;
    return { focused: enlarged, onFocus: () => setFocus(current =>
      current === person.key ? null : person.key),
      picture: <CallCameraPicture person={person} camera={watched} />,
      controls: person.isLocal ? <SelfCameraControls muted={model.muted}
        muteDisabled={model.busy || model.flagsDisabled}
        onMute={() => model.toggle("mute")} /> : undefined };
  };
  const oneToOneVideo = (person: VoiceTileModel, big: boolean): VoiceTileVideo | undefined => {
    const watched = layout.watching.get(person.key);
    if (!watched && !(person.isLocal && camera.on)) return undefined;
    return { focused: big, onFocus: () => undefined,
      picture: <CallCameraPicture person={person} camera={watched} />,
      controls: person.isLocal && big ? <SelfCameraControls muted={model.muted}
        muteDisabled={model.busy || model.flagsDisabled}
        onMute={() => model.toggle("mute")} /> : undefined };
  };
  const local = model.people.find(person => person.isLocal) ?? null;
  const remote = model.people.find(person => !person.isLocal) ?? null;
  const focusVideo = layout.focused === null ? undefined : video(layout.focused, true);
  let stage: ReactNode;
  if (oneToOne && local !== null && remote !== null) {
    const big = swapped ? local : remote, pip = swapped ? remote : local;
    stage = <>
      <div ref={surface} className="call-surface" data-mobile={mobile || undefined}
        data-one-to-one="" data-swapped={swapped || undefined}>
        <ul className="call-one-grid" data-call-roster=""
          aria-label={messages.voice.callPeople(model.people.length)}>
          <CallParticipant key={big.key} person={big} scope={model.scope} dm={dm}
            callRole="big" pressable={false} flipKey={big.key}
            video={oneToOneVideo(big, true)} />
          <CallParticipant key={pip.key} person={pip} scope={model.scope} dm={dm}
            callRole="pip" pressable={false} flipKey={pip.key}
            video={oneToOneVideo(pip, false)} />
        </ul>
      </div>
      <PipDrag surface={surface} pipKey={pip.key} onTap={() => setSwapped(value => !value)} />
    </>;
  } else {
    const columns = callColumns(model.people.length);
    const scrolling = model.people.length > CALL_GRID_MAX;
    stage = <div ref={surface} className="call-surface" data-mobile={mobile || undefined}
      data-focus={focused || undefined} data-grid-scroll={scrolling || undefined}
      style={{ "--call-cols": columns } as CSSProperties}>
      {focused && <div className="call-focus">
        {screen ? <StreamStage name={watchedName ?? model.name} />
          : layout.focused && (focusVideo
            ? <CallFocusCard person={layout.focused} scope={model.scope} dm={dm}
              video={focusVideo} />
            : <CallFocusAvatar person={layout.focused} scope={model.scope} dm={dm}
              onFocus={() => setFocus(null)} />)}
      </div>}
      <div className="call-others">
        {layout.cards.length > 0 && <ul data-call-roster=""
          className={focused ? "call-strip-list" : "call-grid"}
          aria-label={messages.voice.callPeople(model.people.length)}>
          {layout.cards.map(person => <CallParticipant key={person.key} person={person}
            scope={model.scope} dm={dm} flipKey={person.key}
            onFocus={() => setFocus(person.key)}
            video={video(person, false)} />)}
        </ul>}
        <CallCameraPager />
      </div>
    </div>;
  }
  // Compact hides the stage with CSS; the camera videos and the watched canvas stay mounted, so
  // shrinking, hiding and reopening the panel never re-attaches a stream (#189).
  return <>
    {compact && <div className="call-compact" data-call-compact="">
      <ul className="call-compact-faces" aria-label={messages.voice.callPeople(model.people.length)}>
        {model.people.map(person => <CallCompactFace key={person.key} person={person}
          scope={model.scope} dm={dm} />)}
      </ul>
    </div>}
    <div className="call-stage-kept" data-compact-hidden={compact || undefined}>{stage}</div>
    <CallStageBar model={model} showChatToggle={showChatToggle} />
  </>;
}

/** A card's face while the person's camera shows: their picture, or this device's own. */
function CallCameraPicture({ person, camera }: { person: VoiceTileModel; camera?: CameraWatch }) {
  return person.isLocal ? <SelfCameraPicture />
    : camera ? <PeerCameraPicture name={person.name} camera={camera} /> : null;
}

/** More cameras than this device receives at once: their pages. */
function CallCameraPager() {
  const state = useCallMedia(), { messages } = useI18n();
  if (state.pages <= 1) return null;
  return <div className="call-media-pager">
    <HubButton disabled={state.page === 0} onClick={() => callMediaRuntime.setPage(state.page - 1)}>
      {messages.voice.previousCameras}
    </HubButton>
    <span aria-live="polite">{messages.voice.cameraPage(state.page + 1, state.pages)}</span>
    <HubButton disabled={state.page + 1 === state.pages}
      onClick={() => callMediaRuntime.setPage(state.page + 1)}>
      {messages.voice.nextCameras}
    </HubButton>
  </div>;
}

/**
 * A tile that moves between the grid, the enlarged slot and the strip is measured once before
 * and once after the commit and animated from the difference: sizes never animate, only opacity
 * and transform. The small one-to-one picture is left out; it carries its own drag transform.
 */
function useFlip(surface: React.RefObject<HTMLDivElement | null>, signature: string) {
  const previous = useRef(new Map<string, DOMRect>());
  useLayoutEffect(() => {
    const root = surface.current;
    if (root === null) return;
    const next = new Map<string, DOMRect>();
    for (const node of root.querySelectorAll<HTMLElement>(
      "[data-flip-key]:not([data-call-role='pip'])")) {
      const key = node.dataset.flipKey;
      if (key === undefined) continue;
      const after = node.getBoundingClientRect();
      next.set(key, after);
      const before = previous.current.get(key);
      if (before === undefined) continue;
      const dx = before.left - after.left, dy = before.top - after.top;
      const grow = Math.abs(before.width - after.width) > 2 ||
        Math.abs(before.height - after.height) > 2;
      if (Math.abs(dx) < 1 && Math.abs(dy) < 1 && !grow) continue;
      const tokens = getComputedStyle(document.documentElement);
      const duration = parseFloat(tokens.getPropertyValue("--hub-motion-control")) || 180;
      node.animate([
        { transform: `translate(${dx}px, ${dy}px)`, opacity: 0.72 },
        { transform: "none", opacity: 1 },
      ], {
        duration,
        easing: tokens.getPropertyValue("--hub-ease-standard").trim() || "ease",
      });
    }
    previous.current = next;
  }, [signature, surface]);
}

type PipCorner = "tl" | "tr" | "bl" | "br";

/**
 * The small picture in a one-to-one call: dragged with a transform only, kept inside the stage,
 * and snapped to the nearest corner on release. A press that never moves swaps it with the big
 * picture. Sizes are measured on the press and on a resize, never per frame.
 */
function PipDrag({ surface, pipKey, onTap }: {
  surface: React.RefObject<HTMLDivElement | null>; pipKey: string; onTap(): void;
}) {
  const corner = useRef<PipCorner>("br");
  const tap = useRef(onTap);
  tap.current = onTap;
  useLayoutEffect(() => {
    const stage = surface.current;
    const pip = stage?.querySelector<HTMLElement>("[data-call-role='pip']");
    if (stage === null || pip === null || pip === undefined) return undefined;
    // The card that was the small one a moment ago is the big one now: its drag transform goes.
    const big = stage.querySelector<HTMLElement>("[data-call-role='big']");
    if (big !== null) {
      big.style.transform = "";
      big.style.transition = "";
      delete big.dataset.snapping;
      delete big.dataset.dragging;
    }
    let x = 0, y = 0;
    let cleanupDrag: (() => void) | null = null;
    const margin = parseFloat(getComputedStyle(stage).getPropertyValue("--hub-space-3")) || 0;
    // The floating bar keeps the bottom strip; the small card sits above it rather than under it.
    // The bar is a sibling of the kept stage (not of `.call-surface`), so look from their shared root.
    const root = stage.closest<HTMLElement>(".call-expansion-inner");
    const bar = root?.querySelector<HTMLElement>("[data-part='bar']");
    const bottom = 2 * margin + (bar?.offsetHeight ?? 0);
    const bounds = () => {
      const width = stage.clientWidth, height = stage.clientHeight;
      const pipWidth = pip.offsetWidth, pipHeight = pip.offsetHeight;
      return { width, height, pipWidth, pipHeight,
        maxX: Math.max(margin, width - pipWidth - margin),
        maxY: Math.max(margin, height - pipHeight - bottom) };
    };
    const target = (where: PipCorner) => {
      const area = bounds();
      return {
        x: where === "tl" || where === "bl" ? margin : area.maxX,
        y: where === "tl" || where === "tr" ? margin : area.maxY,
      };
    };
    const apply = (nextX: number, nextY: number) => {
      x = nextX; y = nextY;
      pip.style.transform = `translate3d(${x}px, ${y}px, 0)`;
    };
    const place = () => {
      const spot = target(corner.current);
      pip.style.transition = "";
      apply(spot.x, spot.y);
    };
    place();
    const observer = new ResizeObserver(() => {
      if (cleanupDrag === null) place();
    });
    observer.observe(stage);
    const onPointerDown = (event: PointerEvent) => {
      if (event.button !== 0 || cleanupDrag !== null) return;
      if ((event.target as Element).closest("[data-part='video-controls']")) return;
      const pointer = event.pointerId, startX = event.clientX, startY = event.clientY;
      const fromX = x, fromY = y;
      let moved = false;
      pip.setPointerCapture(pointer);
      pip.dataset.dragging = "";
      pip.style.transition = "none";
      const move = (next: PointerEvent) => {
        if (next.pointerId !== pointer) return;
        const dx = next.clientX - startX, dy = next.clientY - startY;
        if (!moved && Math.hypot(dx, dy) < 5) return;
        moved = true;
        const area = bounds();
        apply(Math.min(area.maxX, Math.max(0, fromX + dx)),
          Math.min(area.maxY, Math.max(0, fromY + dy)));
      };
      const end = (next: PointerEvent) => {
        if (next.pointerId !== pointer) return;
        cleanupDrag?.();
        if (!moved) { tap.current(); return; }
        const area = bounds();
        const centerX = x + area.pipWidth / 2, centerY = y + area.pipHeight / 2;
        const where: PipCorner = centerY < area.height / 2
          ? centerX < area.width / 2 ? "tl" : "tr"
          : centerX < area.width / 2 ? "bl" : "br";
        corner.current = where;
        const spot = target(where);
        pip.dataset.snapping = "";
        // One reflow, so the release point is the transition's start.
        void pip.offsetWidth;
        apply(spot.x, spot.y);
      };
      cleanupDrag = () => {
        pip.removeEventListener("pointermove", move);
        pip.removeEventListener("pointerup", end);
        pip.removeEventListener("pointercancel", end);
        pip.removeEventListener("lostpointercapture", end);
        if (pip.hasPointerCapture(pointer)) pip.releasePointerCapture(pointer);
        delete pip.dataset.dragging;
        cleanupDrag = null;
      };
      pip.addEventListener("pointermove", move);
      pip.addEventListener("pointerup", end);
      pip.addEventListener("pointercancel", end);
      pip.addEventListener("lostpointercapture", end);
    };
    const settle = () => {
      delete pip.dataset.snapping;
      pip.style.transition = "";
    };
    pip.addEventListener("pointerdown", onPointerDown);
    pip.addEventListener("transitionend", settle);
    return () => {
      cleanupDrag?.();
      observer.disconnect();
      pip.removeEventListener("pointerdown", onPointerDown);
      pip.removeEventListener("transitionend", settle);
      pip.style.transition = "";
      delete pip.dataset.snapping;
    };
  }, [surface, pipKey]);
  return null;
}
