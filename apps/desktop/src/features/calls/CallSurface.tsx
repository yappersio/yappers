import { ChevronLeft, ChevronRight } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { useCallMedia, useCallMediaStage } from "./useCallMedia";
import { callMediaRuntime } from "./callMediaRuntime";
import { useCallStrip, type CallStripModel } from "./useCallStrip";
import { CallSummary } from "./CallStrip";
import { CallCompactFace } from "./CallParticipant";
import { CallStageBar } from "./CallStageBar";
import { CallAudioNotice } from "./CallAudioNotice";
import { setCallLarge, useCallLarge } from "./callPresentation";
import {
  CALL_AUDIO_TILE_ASPECT, CALL_STRIP_TILE, CALL_STRIP_TWO_ROW_MIN_PLACE, CALL_TILE_ASPECT, callGridFit,
  callGridTileSize, callStageLayout, callStageTiles, callStripFit, orientationOf, stripColumnCount, tileFlipKey,
  tileHasPicture,
  type CallStageInput, type StagePerson,
} from "./callStageModel";
import { CallTileView } from "./CallTile";
import { useStripWheel } from "./stripWheel";
import {
  useMediaVersion, useShareState,
} from "../screenShare/useScreenShare";
import { useAnnouncedStreams } from "../screenShare/screenShareStore";
import { cameraPublisher, screenOn } from "../screenShare/publishers";
import { useCamera } from "./cameraHooks";
import { mediaRegistry } from "../screenShare/watchController";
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
  /** Which host this surface is: the Canvas panel outranks the classic view for one call. */
  host?: "classic" | "canvas";
  /** The Canvas panel header is the place line; the classic call place bar is not repeated. */
  showPlaceBar?: boolean;
  /** A panel too small for the grid shows one row of faces instead. */
  compact?: boolean;
  /** The Canvas panel is hidden or compact: the call's Escape shortcut must not consume it. */
  escapeDisabled?: boolean;
}

export function CallSurface({ forceExpanded = false, host = "classic", showPlaceBar = true,
  compact = false, escapeDisabled = false }: CallSurfaceProps = {}) {
  const model = useCallStrip(), expanded = model !== null && (forceExpanded || model.expanded);
  // In its own place the call is a strip over the conversation; the bar's Enlarge key gives it
  // the whole panel and hides the chat until Shrink. The Canvas panel is always the large stage.
  const chosenLarge = useCallLarge(model?.key ?? "");
  const canvas = host === "canvas";
  const large = canvas || chosenLarge;
  const [open, setOpen] = useState(false), [mounted, setMounted] = useState(expanded);
  // A strip with any picture grows to show it, the chat still under it.
  const [picture, setPicture] = useState(false);
  useEffect(() => {
    if (expanded) setMounted(true);
    const wait = expanded ? null : stageUnmountDelay(document.documentElement.dataset.hubMotion,
      matchMedia("(prefers-reduced-motion: reduce)").matches);
    const timer = wait === null ? null : setTimeout(() => setMounted(false), wait);
    const frame = requestAnimationFrame(() => setOpen(expanded));
    return () => { cancelAnimationFrame(frame); if (timer !== null) clearTimeout(timer); };
  }, [expanded]);
  const standing = useCallMediaStage(model?.key ?? null, expanded, host);
  return model && <>
    {showPlaceBar && !isMobileRuntime() && <CallPlaceBar model={model} />}
    <CallAudioNotice model={model} />
    <div className="call-expansion" data-call-expansion="" data-expanded={open}
      data-size={large ? "large" : "strip"}
      data-picture={picture ? "" : undefined}
      inert={!expanded || undefined} aria-hidden={!expanded || undefined}
      onTransitionEnd={event => {
        if (!expanded && event.target === event.currentTarget.firstElementChild) setMounted(false);
      }}>
      <div className="call-expansion-inner">{mounted && <CallStage model={model} compact={compact}
        strip={!large} escapeDisabled={escapeDisabled}
        onToggleSize={canvas ? undefined : () => setCallLarge(model.key, !large)}
        onPicture={setPicture} secondary={standing === "secondary"} />}</div>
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
 * The call's stage: one shared surface for a direct call, a group and a Space voice channel, in
 * the classic view and in the Canvas call panel. The pure model (`callStageModel.ts`) names every
 * tile and its state; this component lays them out: a 16:9 grid that pages past the device's
 * camera cap, a focus slot with a strip when a tile is pinned or Watch enlarges a live screen, and
 * a phone's one-to-one picture with this device's small draggable tile.
 */
function CallStage({ model, compact, strip, escapeDisabled, onPicture, secondary,
  onToggleSize }: {
  model: CallStripModel; compact: boolean; escapeDisabled: boolean;
  onPicture(picture: boolean): void; secondary: boolean;
  /** The strip over the chat, not the large stage. */
  strip: boolean;
  /** Enlarge or shrink the call; absent where the stage is always large (the Canvas panel). */
  onToggleSize?(): void;
}) {
  const { messages } = useI18n();
  const state = useCallMedia();
  const version = useMediaVersion();
  const [swapped, setSwapped] = useState(false);
  useEffect(() => { setSwapped(false); }, [state.kind, model.key]);
  const streams = useAnnouncedStreams();
  const camera = useCamera();
  const cameraShare = useShareState(cameraPublisher);
  const ownCameraOrientation = orientationOf(cameraShare.encoding);
  const share = useShareState();
  const mobile = isMobileRuntime();
  const dm = useDmCallSpeakers(model.scope.kind === "dm" ? model.scope.callId : "");
  void dm;
  const media = useMemo(() => {
    const map = new Map<string, ReturnType<typeof mediaRegistry.getState>>();
    for (const entry of mediaRegistry.states()) map.set(entry.key, entry);
    return map;
    // `version` is the registry's change counter.
  }, [version]);
  const people: StagePerson[] = useMemo(() => model.people.map(person => ({
    key: person.key,
    accountId: person.accountId,
    deviceId: person.deviceId,
    name: person.name,
    isLocal: person.isLocal,
    muted: person.muted,
    deafened: person.deafened,
  })), [model.people]);
  const ownScreen = screenOn() && (share.phase === "live" || share.phase === "starting");
  const input: CallStageInput = useMemo(() => ({
    people,
    streams,
    media,
    ownCamera: camera.on,
    ownScreen,
    watchedScreen: state.watchedScreen,
    pinned: state.pinned,
    visibleCameras: new Set(state.cameras ?? []),
    device: mobile ? "phone" : "desktop",
    page: state.page,
    pages: state.pages,
    strip,
    ownCameraOrientation,
  }), [people, streams, media, camera.on, ownCameraOrientation, ownScreen,
    state.watchedScreen, state.pinned, state.cameras, mobile, state.page, state.pages, strip]);
  const tiles = useMemo(() => callStageTiles(input), [input]);
  const layout = useMemo(() => callStageLayout(input, tiles), [input, tiles]);
  const surface = useRef<HTMLDivElement | null>(null);
  const [surfaceNode, setSurfaceNode] = useState<HTMLDivElement | null>(null);
  const surfaceRef = useCallback((node: HTMLDivElement | null) => {
    surface.current = node;
    setSurfaceNode(node);
  }, []);
  const [gridNode, setGridNode] = useState<HTMLUListElement | null>(null);
  const [stripNode, setStripNode] = useState<HTMLUListElement | null>(null);
  const gridBox = useBoxSize(gridNode);
  // A call with no picture at all gives every tile the square box: the same box for an avatar as
  // for a camera, so a voice-only call reads as large as the room allows.
  const audioOnly = layout.grid.length > 0 && layout.grid.every(tile => !tileHasPicture(tile));
  const fit = useMemo(() => callGridFit(layout.grid.length, gridBox.width, gridBox.height, 8,
    audioOnly ? CALL_AUDIO_TILE_ASPECT : CALL_TILE_ASPECT),
  [layout.grid.length, gridBox.width, gridBox.height, audioOnly]);
  // A voice-only strip keeps one comfortable square per person: one row, two, then a sideways
  // scroll, sized by its width alone so it never grows over the chat.
  const stripTile = mobile ? CALL_STRIP_TILE.phone : CALL_STRIP_TILE.desktop;
  const voiceStrip = strip && audioOnly;
  // A short place (the call and its chat) keeps the strip to one row, so the chat is never
  // squeezed under two rows of squares.
  const placeBox = useBoxSize(surfaceNode?.closest<HTMLElement>(".call-chat-layout") ?? null);
  const stripRows = placeBox.height > 0 && placeBox.height < CALL_STRIP_TWO_ROW_MIN_PLACE ? 1 : 2;
  const stripFit = useMemo(() => callStripFit(layout.grid.length, gridBox.width, stripTile, 8,
    stripRows), [layout.grid.length, gridBox.width, stripTile, stripRows]);
  // Every grid tile gets its measured box in px: a flex item's height is never left to
  // `aspect-ratio`, which WebKit (the macOS app) collapsed to a thin strip of clipped tiles.
  const tileSize = useMemo(() => voiceStrip ? null : callGridTileSize(fit, gridBox.width,
    gridBox.height, 8, audioOnly ? CALL_AUDIO_TILE_ASPECT : CALL_TILE_ASPECT),
  [voiceStrip, fit, gridBox.width, gridBox.height, audioOnly]);
  // An enlarged picture keeps the others beside it on a wide stage and in any desktop strip,
  // whose height is the scarce side.
  const surfaceBox = useBoxSize(surfaceNode);
  const beside = !mobile && (strip || surfaceBox.width > 1000);
  const stripEdges = useStripOverflow(stripNode);
  const gridEdges = useStripOverflow(gridNode, layout.grid.length);
  useStripWheel(stripNode);
  useStripWheel(gridNode);
  const stripBox = useBoxSize(stripNode);
  const stripColumns = stripColumnCount(stripBox.width);
  // A compact Canvas panel has no room for a grid beside a live screen: the open screen fills it.
  const compactScreenTile = compact
    ? layout.tiles.find(tile => tile.state === "screen-watched") ?? null : null;
  const focusTile = layout.focused ??
    (compactScreenTile === null ? null : { ...compactScreenTile, focused: true });
  const stripTiles = focusTile === null ? []
    : focusTile === layout.focused ? layout.strip
      : layout.tiles.filter(tile => tile.id !== focusTile.id);
  const signature = `${model.key}:${layout.mode}:${state.page}:${state.pinned ?? ""}:` +
    `${state.watchedScreen ?? ""}:${tiles.length}:${focusTile?.id ?? ""}:${fit.columns}:` +
    `${audioOnly ? "audio" : "picture"}:${strip ? `strip-${stripFit.rows}` : "large"}`;
  const tilesRef = useRef(tiles);
  tilesRef.current = tiles;
  useFlip(surface, signature);
  useEscapeTo(!escapeDisabled && layout.focused !== null, () => callMediaRuntime.clearFocus());
  const picture = layout.tiles.some(tileHasPicture);
  useEffect(() => { onPicture(picture); }, [picture, onPicture]);

  // Every rendered camera tile reports its measured height; selection turns it into low/main.
  useLayoutEffect(() => {
    const root = surface.current;
    if (root === null) return undefined;
    let frame = 0;
    const report = () => {
      frame = 0;
      const byFlip = new Map(tilesRef.current.map(tile => [tileFlipKey(tile), tile]));
      const measured: { peer: { accountId: string; deviceId: string }; height: number }[] = [];
      for (const node of root.querySelectorAll<HTMLElement>("[data-call-tile][data-kind='camera']")) {
        const key = node.dataset.flipKey;
        const tile = key === undefined ? undefined : byFlip.get(key);
        if (tile?.peer === null || tile === undefined) continue;
        measured.push({ peer: { accountId: tile.peer.accountId,
          deviceId: tile.peer.deviceId }, height: node.getBoundingClientRect().height });
      }
      callMediaRuntime.setTiles(measured.map(({ peer, height }) => ({
        peer, track: "camera", height,
      })));
    };
    const schedule = () => { if (frame === 0) frame = requestAnimationFrame(report); };
    const observer = new ResizeObserver(schedule);
    observer.observe(root);
    schedule();
    return () => { observer.disconnect(); if (frame !== 0) cancelAnimationFrame(frame); };
  }, [signature]);

  const pin = (tileId: string) => {
    callMediaRuntime.setPinned(state.pinned === tileId ? null : tileId);
  };
  const compactScreen = compact && focusTile?.kind === "screen";
  const offPage = tiles.filter(tile => tile.offPage);
  const offPageList = offPage.length === 0 ? null : (
    <ul className="call-offpage" aria-hidden="true">
      {offPage.map(tile => <CallTileView key={`off-${tile.id}`} tile={tile}
        onPin={() => undefined} />)}
    </ul>
  );
  const canSwap = layout.focused?.kind === "camera" && layout.small.length === 1 &&
    layout.small[0]?.kind === "camera";
  const bigTile = canSwap && swapped ? layout.small[0]! : layout.big;
  const smallTiles = canSwap && swapped ? (layout.big === null ? [] : [layout.big]) : layout.small;
  const stage = secondary ? (
    <div ref={surfaceRef} className="call-surface" data-secondary="">
      <p className="call-shown-elsewhere" role="status">{messages.voice.shownInCallPanel}</p>
    </div>
  ) : layout.mode === "one-to-one" && bigTile !== null ? (
    <div ref={surfaceRef} className="call-surface" data-mobile="" data-one-to-one=""
      data-strip={strip || undefined}>
      <ul className="call-one-grid" data-call-roster=""
        aria-label={messages.voice.callPeople(model.people.length)}>
        <CallTileView tile={bigTile} size="big" onPin={() => pin(bigTile.id)} />
        {smallTiles.map(tile => <CallTileView key={tile.id} tile={tile}
          size="small" onPin={() => pin(tile.id)} />)}
      </ul>
      {canSwap && <PipDrag surface={surface} pipKey={smallTiles[0]?.id ?? ""}
        onTap={() => setSwapped(value => !value)} />}
    </div>
  ) : focusTile !== null ? (
    <div ref={surfaceRef} className="call-surface" data-mobile={mobile || undefined}
      data-strip={strip || undefined} data-beside={beside || undefined}
      data-focus="" data-compact-screen={compactScreen || undefined}>
      <div className="call-focus">
        <div className="call-focus-frame">
          <CallTileView tile={focusTile} onPin={() => pin(focusTile.id)} />
        </div>
      </div>
      <div className="call-others">
        <div className="call-strip-frame">
          <ul ref={setStripNode} data-call-roster="" className="call-strip-list"
            tabIndex={0} aria-label={messages.voice.callPeople(model.people.length)}
            style={{ "--call-strip-cols": stripColumns } as CSSProperties}
            data-overflow-start={stripEdges.start || undefined}
            data-overflow-end={stripEdges.end || undefined}
            onKeyDown={event => {
              const delta = event.key === "ArrowLeft" || event.key === "ArrowUp" ? -1
                : event.key === "ArrowRight" || event.key === "ArrowDown" ? 1 : 0;
              if (delta === 0) return;
              event.preventDefault();
              scrollByTile(event.currentTarget, delta);
            }}>
            {stripTiles.map(tile => <CallTileView key={tile.id} tile={tile}
              onPin={() => pin(tile.id)} />)}
          </ul>
          {stripEdges.start && <button type="button" className="call-strip-step" data-side="start"
            aria-label={messages.voice.previousCameras}
            onClick={() => { if (stripNode !== null) scrollByTile(stripNode, -1); }}>
            <ChevronLeft size={16} aria-hidden="true" />
          </button>}
          {stripEdges.end && <button type="button" className="call-strip-step" data-side="end"
            aria-label={messages.voice.nextCameras}
            onClick={() => { if (stripNode !== null) scrollByTile(stripNode, 1); }}>
            <ChevronRight size={16} aria-hidden="true" />
          </button>}
        </div>
        {offPageList}
        <CallCameraPager />
      </div>
    </div>
  ) : (
    <div ref={surfaceRef} className="call-surface" data-mobile={mobile || undefined}
      data-strip={strip || undefined}
      data-audio-only={audioOnly || undefined}
      data-grid-scroll={(!voiceStrip && fit.scroll) || undefined}
      style={{
        "--call-cols": voiceStrip ? stripFit.columns : fit.columns,
        "--call-strip-tile": `${stripTile}px`,
        "--call-strip-rows": stripFit.rows,
        ...(tileSize === null ? {} : {
          "--call-tile-w": `${tileSize.width}px`,
          "--call-tile-h": `${tileSize.height}px`,
        }),
      } as CSSProperties}>
      {layout.grid.length > 0 && <ul ref={setGridNode} data-call-roster="" className="call-grid"
        data-audio-only={audioOnly || undefined}
        data-sized={tileSize !== null || undefined}
        data-voice-strip={voiceStrip ? stripFit.scroll ? "scroll" : "wrap" : undefined}
        data-overflow-start={((voiceStrip || fit.scroll) && gridEdges.start) || undefined}
        data-overflow-end={((voiceStrip || fit.scroll) && gridEdges.end) || undefined}
        data-scroll={(!voiceStrip && fit.scroll) || undefined}
        aria-label={messages.voice.callPeople(model.people.length)}>
        {layout.grid.map(tile => <CallTileView key={tile.id} tile={tile} onPin={() => pin(tile.id)} />)}
      </ul>}
      {offPageList}
      <CallCameraPager />
    </div>
  );
  // Compact hides the stage with CSS; the camera pictures and the watched canvas stay mounted, so
  // shrinking, hiding and reopening the panel never re-attaches a stream (#189).
  return <>
    {compact && !compactScreen && (
      <div className="call-compact" data-call-compact="">
        <ul className="call-compact-faces" aria-label={messages.voice.callPeople(model.people.length)}>
          {model.people.map(person => <CallCompactFace key={person.key} person={person}
            scope={model.scope} dm={dm} />)}
        </ul>
      </div>
    )}
    <div className="call-stage-kept" data-compact-hidden={(compact && !compactScreen) || undefined}>
      {stage}
    </div>
    <CallStageBar model={model} large={!strip} onToggleSize={onToggleSize} />
  </>;
}

/** The box a measured element lays out in; `0 x 0` before its first measure. */
function useBoxSize(node: HTMLElement | null) {
  const [size, setSize] = useState({ width: 0, height: 0 });
  useLayoutEffect(() => {
    if (node === null) return undefined;
    const read = () => {
      const next = { width: node.clientWidth, height: node.clientHeight };
      setSize(previous => previous.width === next.width && previous.height === next.height
        ? previous : next);
    };
    const observer = new ResizeObserver(read);
    observer.observe(node);
    read();
    return () => observer.disconnect();
  }, [node]);
  return size;
}

/**
 * Which ends of a strip overflow, for its edge fades: it follows a resize (a panel grows, the
 * narrow stage stacks the strip) and its own scrolling, and goes quiet at the end it reached.
 */
function useStripOverflow(node: HTMLElement | null, count?: number) {
  const [edges, setEdges] = useState({ start: false, end: false });
  useEffect(() => {
    if (node === null) return undefined;
    const update = () => {
      const horizontal = node.scrollWidth > node.clientWidth + 1;
      const position = horizontal ? node.scrollLeft : node.scrollTop;
      const extent = horizontal ? node.clientWidth : node.clientHeight;
      const total = horizontal ? node.scrollWidth : node.scrollHeight;
      const next = { start: position > 1, end: position + extent < total - 1 };
      setEdges(previous => previous.start === next.start && previous.end === next.end
        ? previous : next);
    };
    const observer = new ResizeObserver(update);
    observer.observe(node);
    node.addEventListener("scroll", update, { passive: true });
    update();
    return () => {
      observer.disconnect();
      node.removeEventListener("scroll", update);
    };
    // `count`: a tile joining or leaving changes the overflow without resizing the box.
  }, [node, count]);
  return edges;
}

/** One tile left or right, keeping the strip on whole tiles (scroll-snap does the rest). */
function scrollByTile(node: HTMLElement, delta: number) {
  const horizontal = node.scrollWidth > node.clientWidth + 1;
  const tile = node.firstElementChild as HTMLElement | null;
  const extent = (horizontal ? tile?.offsetWidth : tile?.offsetHeight) ?? 160;
  const gap = parseFloat(getComputedStyle(node).columnGap) || 8;
  const step = extent + gap;
  node.scrollBy({ left: horizontal ? delta * step : 0, top: horizontal ? 0 : delta * step });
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
    const moves: { node: HTMLElement; dx: number; dy: number }[] = [];
    for (const node of root.querySelectorAll<HTMLElement>(
      "[data-flip-key]:not([data-size='small'])")) {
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
      moves.push({ node, dx, dy });
    }
    previous.current = next;
    if (!moves.length || document.documentElement.dataset.hubMotion === "reduced" ||
        matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    // Read every tile before the first animation invalidates computed style.
    const tokens = getComputedStyle(document.documentElement);
    const duration = parseFloat(tokens.getPropertyValue("--hub-motion-control")) || 180;
    const easing = tokens.getPropertyValue("--hub-ease-standard").trim() || "ease";
    const animations = moves.map(({ node, dx, dy }) =>
      node.animate([
        { transform: `translate(${dx}px, ${dy}px)`, opacity: 0.72 },
        { transform: "none", opacity: 1 },
      ], { duration, easing }),
    );
    return () => { for (const animation of animations) animation.cancel(); };
  }, [signature, surface]);
}

type PipCorner = "tl" | "tr" | "bl" | "br";

/**
 * The small picture in a phone's one-to-one call: dragged with a transform only, kept inside the
 * stage, and snapped to the nearest corner on release. A press that never moves swaps it with the
 * big picture. Sizes are measured on the press and on a resize, never per frame.
 */
function PipDrag({ surface, pipKey, onTap }: {
  surface: React.RefObject<HTMLDivElement | null>; pipKey: string; onTap(): void;
}) {
  const corner = useRef<PipCorner>("tr");
  const tap = useRef(onTap);
  tap.current = onTap;
  useLayoutEffect(() => {
    const stage = surface.current;
    const pip = stage?.querySelector<HTMLElement>("[data-size='small']");
    if (stage === null || pip === null || pip === undefined) return undefined;
    const big = stage.querySelector<HTMLElement>("[data-size='big']");
    if (big !== null) {
      big.style.transform = "";
      big.style.transition = "";
      delete big.dataset.snapping;
      delete big.dataset.dragging;
    }
    let x = 0, y = 0;
    let cleanupDrag: (() => void) | null = null;
    const margin = parseFloat(getComputedStyle(stage).getPropertyValue("--hub-space-3")) || 0;
    const root = stage.closest<HTMLElement>(".call-expansion-inner");
    // Only the large stage's floating bar covers the picture; the strip's bar sits under it.
    const bar = root?.querySelector<HTMLElement>("[data-part='bar'][data-floating]");
    const label = stage.querySelector<HTMLElement>("[data-size='big'] > .call-tile-label");
    const bottom = 2 * margin + (bar?.offsetHeight ?? 0) + (label?.offsetHeight ?? 0);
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
