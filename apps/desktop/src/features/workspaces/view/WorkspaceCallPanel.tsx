/**
 * The Canvas call panel (option b of the #194 proposal): one floating frame per Canvas, outside
 * the saved workspace document, that mounts `CallSurface` once while a call runs. It reuses the
 * Canvas window chrome and the same clamped floating geometry, but its own small gesture keeps
 * the stage mounted through moves, resizes, focus changes and hiding.
 */
import { PhoneCall, X } from "lucide-react";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type PointerEvent as ReactPointerEvent,
} from "react";

import { useI18n } from "../../../i18n/I18nProvider";
import { HubIconButton } from "../../../shared/ui/primitive/HubButton";
import { RelayCutRing } from "../../../shared/ui/geometry/RelayCutRing";
import { HubTooltip } from "../../../shared/ui/primitive/HubTooltip";
import { CallSurface } from "../../calls/CallSurface";
import { registerCanvasCallOpener } from "../../calls/callPresentation";
import { useActiveCallOwner } from "../../calls/useCallMedia";
import { useCallStrip } from "../../calls/useCallStrip";
import { paintWorkspaceRect } from "../motion/rectMotion";
import { fetchScopedSpaceChannels } from "../../scopedSpaces/scopedSpaceQueries";
import { scopedChannelsKey, scopedVoiceParticipantsKey } from "../../scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "../../scopedSpaces/scopedSpaceQueryStore";
import { fetchScopedVoiceParticipants } from "../../scopedSpaces/scopedVoiceParticipantsQuery";
import { clampedFloatingRect } from "../input/interactionModel";
import type { WorkspaceCorner, WorkspaceRect } from "../model/types";
import { showCanvasCallPanel } from "../state/canvasCallPanel";
import "./workspaceCallPanel.css";

const MIN_WIDTH = 240;
const MIN_HEIGHT = 160;

/** One keyboard step for moving or resizing, the same 20 px the corner handles use. */
function arrowStep(key: string): { x: number; y: number } | null {
  if (!key.startsWith("Arrow")) return null;
  return {
    x: key === "ArrowLeft" ? -20 : key === "ArrowRight" ? 20 : 0,
    y: key === "ArrowUp" ? -20 : key === "ArrowDown" ? 20 : 0,
  };
}

function clampRect(rect: WorkspaceRect, bounds: WorkspaceRect): WorkspaceRect {
  const width = Math.max(Math.min(MIN_WIDTH, bounds.width), Math.min(rect.width, bounds.width));
  const height = Math.max(Math.min(MIN_HEIGHT, bounds.height), Math.min(rect.height, bounds.height));
  return clampedFloatingRect({ ...rect, width, height }, bounds);
}

function defaultRect(bounds: WorkspaceRect): WorkspaceRect {
  const width = Math.max(Math.min(MIN_WIDTH, bounds.width), Math.min(520, Math.round(bounds.width * .38)));
  const height = Math.max(Math.min(MIN_HEIGHT, bounds.height), Math.min(560, Math.round(bounds.height * .62)));
  return clampedFloatingRect({
    x: bounds.x + bounds.width - width - Math.min(20, bounds.width / 8),
    // Below a top row's 38 px window header, so the panel never covers the chat's own call keys.
    y: bounds.y + Math.min(56, bounds.height / 8),
    width,
    height,
  }, bounds);
}

function resized(rect: WorkspaceRect, corner: WorkspaceCorner, dx: number, dy: number,
  bounds: WorkspaceRect): WorkspaceRect {
  const minWidth = Math.min(MIN_WIDTH, bounds.width), minHeight = Math.min(MIN_HEIGHT, bounds.height);
  let left = rect.x, top = rect.y, right = rect.x + rect.width, bottom = rect.y + rect.height;
  if (corner.includes("w")) left = Math.max(bounds.x, Math.min(left + dx, right - minWidth));
  else right = Math.max(left + minWidth, Math.min(right + dx, bounds.x + bounds.width));
  if (corner.includes("n")) top = Math.max(bounds.y, Math.min(top + dy, bottom - minHeight));
  else bottom = Math.max(top + minHeight, Math.min(bottom + dy, bounds.y + bounds.height));
  return { x: left, y: top, width: right - left, height: bottom - top };
}

interface Drag {
  kind: "move" | "resize";
  corner?: WorkspaceCorner;
  startX: number;
  startY: number;
  rect: WorkspaceRect;
  latest: WorkspaceRect;
  pointerId: number;
  frame: number;
}

export function WorkspaceCallPanel({ accountId, bounds, hidden, raised, aboveLayer, onRaise, onHide }: {
  accountId: string;
  bounds: WorkspaceRect;
  hidden: boolean;
  /** The reader pressed or focused the panel: it moves above every floating window. */
  raised: boolean;
  /** The layer a raised panel takes, one step above the highest floating window. */
  aboveLayer: number;
  onRaise(): void;
  onHide(): void;
}) {
  const { messages } = useI18n();
  const text = messages.workspaces;
  const model = useCallStrip();
  const owner = useActiveCallOwner();
  const scoped = owner?.kind === "scoped" ? owner.channel : null;
  const [rect, setRect] = useState(() => defaultRect(bounds));
  const [compact, setCompact] = useState(false);
  const frame = useRef<HTMLDivElement | null>(null);
  const body = useRef<HTMLDivElement | null>(null);
  const current = useRef({ rect, bounds });
  current.current = { rect, bounds };
  const drag = useRef<Drag | null>(null);
  const hiddenRef = useRef(hidden); hiddenRef.current = hidden;
  const latestSize = useRef<{ width: number; height: number } | null>(null);

  const paint = useCallback((next: WorkspaceRect) => {
    const element = frame.current;
    if (element === null) return;
    paintWorkspaceRect(element, next, false);
  }, []);

  useLayoutEffect(() => { paint(rect); }, [paint, rect]);
  useEffect(() => { setRect(value => clampRect(value, bounds)); }, [bounds.width, bounds.height, bounds.x, bounds.y]);

  useLayoutEffect(() => {
    registerCanvasCallOpener(() => showCanvasCallPanel());
    return () => registerCanvasCallOpener(null);
  }, []);

  useEffect(() => {
    if (scoped === null || scopedSpaceQueryStore.getState().accountId !== accountId) return undefined;
    const query = scopedSpaceQueryStore.getState();
    const release = query.retainWorkspace(accountId, scopedVoiceParticipantsKey(scoped.spaceId, scoped.channelId));
    void fetchScopedVoiceParticipants(scopedSpaceQueryStore, scoped.spaceId, scoped.channelId);
    if (query.entries[scopedChannelsKey(scoped.spaceId)] === undefined) {
      void fetchScopedSpaceChannels(scopedSpaceQueryStore, scoped.spaceId);
    }
    return release;
  }, [accountId, scoped?.spaceId, scoped?.channelId]);

  useEffect(() => {
    const element = body.current;
    if (element === null) return undefined;
    let frame = 0;
    const observer = new ResizeObserver(([entry]) => {
      if (entry === undefined || hiddenRef.current) return;
      const { width, height } = entry.contentRect;
      // A hidden panel reports 0x0; never let that become the compact decision.
      if (width === 0 && height === 0) return;
      latestSize.current = { width, height };
      if (frame !== 0) return;
      // Commit the compact swap after the observation frame; a synchronous swap inside the
      // observer can resize the body again and make the browser report an RO loop. Read the
      // latest entry, not the one that happened to schedule this frame.
      frame = requestAnimationFrame(() => {
        frame = 0;
        const size = latestSize.current;
        if (size === null) return;
        const next = size.width < 320 || size.height < 220;
        setCompact(current => current === next ? current : next);
      });
    });
    observer.observe(element);
    return () => { observer.disconnect(); if (frame !== 0) cancelAnimationFrame(frame); };
  }, []);

  // On show the first frame must already know whether the panel is compact: measure before paint,
  // so the faces row never flashes over the grid while the observer catches up.
  useLayoutEffect(() => {
    if (hidden) return;
    const element = body.current;
    if (element === null) return;
    const width = element.clientWidth, height = element.clientHeight;
    if (width === 0 && height === 0) return;
    latestSize.current = { width, height };
    setCompact(width < 320 || height < 220);
  }, [hidden]);

  useEffect(() => {
    const move = (event: PointerEvent) => {
      const active = drag.current;
      if (active === null || event.pointerId !== active.pointerId) return;
      const dx = event.clientX - active.startX, dy = event.clientY - active.startY;
      const next = active.kind === "move"
        ? clampedFloatingRect({ ...active.rect, x: active.rect.x + dx, y: active.rect.y + dy }, current.current.bounds)
        : resized(active.rect, active.corner!, dx, dy, current.current.bounds);
      active.latest = next;
      if (active.frame === 0) {
        active.frame = requestAnimationFrame(() => {
          const live = drag.current;
          if (live === null) return;
          live.frame = 0;
          paint(live.latest);
        });
      }
    };
    const stop = (commit: boolean) => (event: PointerEvent) => {
      const active = drag.current;
      if (active === null || event.pointerId !== active.pointerId) return;
      drag.current = null;
      if (active.frame !== 0) cancelAnimationFrame(active.frame);
      const next = commit ? active.latest : active.rect;
      paint(next);
      setRect(next);
    };
    const up = stop(true), cancelled = stop(false);
    const cancel = () => {
      const active = drag.current;
      if (active === null) return;
      drag.current = null;
      if (active.frame !== 0) cancelAnimationFrame(active.frame);
      paint(active.rect);
      setRect(active.rect);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", cancelled);
    window.addEventListener("blur", cancel);
    return () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", cancelled);
      window.removeEventListener("blur", cancel);
      cancel();
    };
  }, [paint]);

  useEffect(() => {
    if (!hidden) return;
    const active = drag.current;
    if (active === null) return;
    drag.current = null;
    if (active.frame !== 0) cancelAnimationFrame(active.frame);
    paint(active.rect);
    setRect(active.rect);
  }, [hidden, paint]);

  const begin = (kind: Drag["kind"], event: ReactPointerEvent<HTMLElement>, corner?: WorkspaceCorner) => {
    if (event.button !== 0 || event.isPrimary === false || hidden) return;
    if (kind === "move" && event.target instanceof Element &&
      event.target.closest("button,input,textarea,[contenteditable=true]")) return;
    event.preventDefault();
    const start = current.current.rect;
    drag.current = { kind, corner, startX: event.clientX, startY: event.clientY,
      rect: start, latest: start, pointerId: event.pointerId, frame: 0 };
    try { event.currentTarget.setPointerCapture(event.pointerId); } catch { /* A synthetic press needs no capture. */ }
  };

  const title = model?.name ?? (scoped !== null ? messages.voice.panelLabel : messages.calls.panelLabel);
  const status = model?.status ?? "";
  const layerStyle = raised ? { "--workspace-call-layer": aboveLayer } as CSSProperties : undefined;
  return <div ref={frame} className="workspace-call-panel" data-workspace-call-panel hidden={hidden}
    style={{ width: rect.width, height: rect.height, ...layerStyle }}
    onPointerDownCapture={onRaise} onFocusCapture={onRaise}
    onKeyDown={event => { event.stopPropagation(); }}>
    <div className="workspace-material is-floating" aria-hidden="true" />
    <section className="workspace-window is-floating" role="region" aria-label={title}
      data-workspace-call-window="">
      <RelayCutRing />
      <header className="workspace-window-header" data-workspace-grip="call-panel" tabIndex={0}
        aria-label={title} onPointerDown={event => begin("move", event)}
        onKeyDown={event => {
          if (event.target !== event.currentTarget) return;
          const delta = arrowStep(event.key);
          if (delta === null) return;
          event.preventDefault(); event.stopPropagation();
          setRect(value => clampedFloatingRect({ ...value, x: value.x + delta.x, y: value.y + delta.y },
            current.current.bounds));
        }}>
        <PhoneCall aria-hidden="true" className="workspace-window-kind" size={14} />
        <div className="workspace-window-identity">
          <HubTooltip kind="truncation" label={title}><span className="workspace-window-title" data-type="panel-title" data-user-text="">{title}</span></HubTooltip>
          {status !== "" && <span className="workspace-window-subtitle" data-type="caption">{status}</span>}
        </div>
        <div className="workspace-window-actions">
          <HubIconButton size="sm" label={messages.common.close} data-workspace-call="close"
            onClick={onHide} icon={<X size={14} aria-hidden="true" />} />
        </div>
      </header>
      <div ref={body} className="workspace-window-body" data-workspace-body="true">
        <CallSurface forceExpanded host="canvas" showPlaceBar={false}
          compact={compact} escapeDisabled={hidden || compact} />
      </div>
    </section>
    {!hidden && (["nw", "ne", "sw", "se"] as const).map(corner => <button key={corner} type="button"
      className={`workspace-corner is-${corner} is-floating`} aria-label={text.resize}
      data-resize-axis="both" onPointerDown={event => begin("resize", event, corner)}
      onKeyDown={event => {
        const delta = arrowStep(event.key);
        if (delta === null) return;
        event.preventDefault(); event.stopPropagation();
        if (delta.x === 0 && delta.y === 0) return;
        setRect(value => resized(value, corner, delta.x, delta.y, current.current.bounds));
      }} />)}
  </div>;
}
