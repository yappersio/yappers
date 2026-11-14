import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type PointerEvent as ReactPointerEvent, type RefObject } from "react";
import { alignedWidthBoundary, cornerBoundaries, dockWindow, insertWindow, layoutGap, projectWorkspace, resizeCorner, resizeSplit } from "../model/tree";
import { resizeSnapLines, snapGuidePosition, snapResizeEdge, type ResizeEdge, type ResizeSnapLines } from "../model/snap";
import { heldContentWidth, paintWorkspaceRect } from "../motion/rectMotion";
import { sourceKey, type SplitGeometry, type Workspace, type WorkspaceCorner, type WorkspaceProjection, type WorkspaceRect, type WorkspaceWindow } from "../model/types";
import { clampedFloatingRect, droppedWorkspace, gestureProjection, liftedWindowRect, pointInRect, type WorkspaceDropTarget, type WorkspacePoint } from "./interactionModel";
import { resolveWorkspaceDropIntent, type WorkspaceDropIntent } from "./dropIntent";

type Gesture = {
  kind: "move" | "corner" | "split";
  original: Workspace;
  pointerId: number;
  element: HTMLElement;
  start: WorkspacePoint;
  latest: WorkspacePoint;
  started: boolean;
  id: string;
  rect: WorkspaceRect;
  corner?: WorkspaceCorner;
  split?: SplitGeometry;
  source?: WorkspaceWindow;
  target: WorkspaceDropTarget | null;
  intent: WorkspaceDropIntent | null;
  proposal: Workspace;
  bounds: WorkspaceRect;
  projection: WorkspaceProjection;
  /** The guide lines this resize catches, fixed where the drag starts. */
  snapLines: ResizeSnapLines;
  /** The line each dragged axis started on, and whether it has left the snap distance since. */
  startLines: { x: number | null; y: number | null };
  released: { x: boolean; y: boolean };
  /** The guide lines the current frame shows, in stage coordinates. */
  snap: { x: number | null; y: number | null };
  renderedTarget?: string;
  /** Each window body's width while a live resize holds it (`heldContentWidth`). */
  bodyWidths: Map<string, number>;
};

interface GestureVisual {
  kind: Gesture["kind"];
  id: string;
  presentation: Workspace;
  projection: WorkspaceProjection;
  snap: Gesture["snap"];
  guide: { intent: WorkspaceDropIntent; rect: WorkspaceRect } | null;
}

interface Options {
  workspace: Workspace;
  bounds: WorkspaceRect;
  gap: number;
  stage: RefObject<HTMLDivElement | null>;
  onCommit(workspace: Workspace): void;
  onFocus(id: string): void;
}

const localRect = (rect: DOMRect, parent: DOMRect): WorkspaceRect => ({ x: rect.left - parent.left, y: rect.top - parent.top, width: rect.width, height: rect.height });
const clampValue = (n: number, low: number, high: number) => Math.max(low, Math.min(high, n));

export function useWorkspaceGestures(options: Options) {
  const current = useRef(options); current.current = options;
  const gesture = useRef<Gesture | null>(null);
  const frame = useRef(0);
  const completedAt = useRef(0);
  const [visual, setVisual] = useState<GestureVisual | null>(null);
  const surfaces = useRef(new Map<string, { content: HTMLElement; material: HTMLElement; body: HTMLElement | null }>());

  // Pointer frames write only owned geometry, and only for windows whose rectangle changed. React
  // commits on pickup/target change/end, so live source bodies and their subscriptions do not
  // re-render for every pixel. In a live resize the frame and glass follow the pointer, while the
  // body holds its width until the frame outgrows it or leaves it 48 px behind (`heldContentWidth`):
  // its timeline reflows once per step, and not at all on pickup.
  const paintDirect = useCallback((active: Gesture) => {
    for (const [id, rect] of active.projection.rects) {
      if (active.kind === "move" && id !== active.id) continue;
      const pair = surfaces.current.get(id);
      if (!pair) continue;
      paintWorkspaceRect(pair.material, rect, active.kind === "move");
      const changed = paintWorkspaceRect(pair.content, rect, active.kind === "move");
      if (changed && active.kind !== "move" && pair.body) {
        const held = heldContentWidth(active.bodyWidths.get(id) ?? rect.width, rect.width);
        active.bodyWidths.set(id, held);
        const width = `${held}px`;
        if (pair.body.style.width !== width) pair.body.style.width = width;
      }
    }
  }, []);

  /** The bodies take their window's width again once a live resize ends. */
  const releaseBodies = useCallback(() => {
    for (const { body } of surfaces.current.values()) if (body && body.style.width) body.style.width = "";
  }, []);

  useLayoutEffect(() => {
    surfaces.current.clear();
    current.current.stage.current?.querySelectorAll<HTMLElement>("[data-workspace-window]").forEach(content => {
      const material = content.previousElementSibling;
      const body = content.querySelector<HTMLElement>(":scope > [data-workspace-body]");
      if (material instanceof HTMLElement && material.classList.contains("workspace-material")) surfaces.current.set(content.dataset.workspaceWindow!, { content, material, body });
    });
    if (gesture.current?.started && gesture.current.kind !== "move") paintDirect(gesture.current);
  }, [visual, options.workspace.windows, paintDirect]);

  const displayedRect = useCallback((id: string): WorkspaceRect | null => {
    const element = surfaces.current.get(id)?.content, parent = current.current.stage.current;
    return element?.isConnected && parent ? localRect(element.getBoundingClientRect(), parent.getBoundingClientRect()) : null;
  }, []);

  const local = useCallback((clientX: number, clientY: number): WorkspacePoint => {
    const rect = current.current.stage.current?.getBoundingClientRect();
    return { x: clientX - (rect?.left ?? 0), y: clientY - (rect?.top ?? 0) };
  }, []);

  const calculate = useCallback((point: WorkspacePoint) => {
    const active = gesture.current;
    if (!active) return;
    active.latest = point;
    if (!active.started && Math.hypot(point.x - active.start.x, point.y - active.start.y) < 6) return;
    const starting = !active.started;
    if (starting) {
      // The stage owns capture for the entire gesture, including its outer padding.
      const stable = current.current.stage.current;
      if (stable) { try { stable.setPointerCapture(active.pointerId); active.element = stable; } catch { /* Detached surfaces cancel through the window listener. */ } }
    }
    active.started = true;
    const { bounds, gap } = current.current;
    const actualGap = layoutGap(active.original.gaps, gap);
    const delta = { x: point.x - active.start.x, y: point.y - active.start.y };
    if (active.kind === "corner") {
      const corner = active.corner!;
      const edgeX = active.rect.x + (corner.includes("w") ? 0 : active.rect.width);
      const edgeY = active.rect.y + (corner.includes("n") ? 0 : active.rect.height);
      const x = snapResizeEdge(edgeX + delta.x, active.snapLines.x, active.startLines.x!, active.released.x);
      const y = snapResizeEdge(edgeY + delta.y, active.snapLines.y, active.startLines.y!, active.released.y);
      active.released.x = x.released;
      active.released.y = y.released;
      active.proposal = resizeCorner(active.original, active.id, corner, { x: x.value - edgeX, y: y.value - edgeY }, bounds, gap);
      active.projection = gestureProjection(active.proposal, bounds, gap);
      // A clamped or ignored edge never reaches its guide; keep the guide off then.
      const rect = active.projection.rects.get(active.id);
      const liveX = rect && (corner.includes("w") ? rect.x : rect.x + rect.width);
      const liveY = rect && (corner.includes("n") ? rect.y : rect.y + rect.height);
      active.snap = {
        x: x.guide !== null && liveX !== undefined && Math.abs(liveX - x.value) <= .5
          ? snapGuidePosition(x.guide, corner.includes("e") ? "trailing" : "leading", bounds.x, bounds.x + bounds.width, actualGap) : null,
        y: y.guide !== null && liveY !== undefined && Math.abs(liveY - y.value) <= .5
          ? snapGuidePosition(y.guide, corner.includes("s") ? "trailing" : "leading", bounds.y, bounds.y + bounds.height, actualGap) : null,
      };
    } else if (active.kind === "split") {
      const split = active.split!, axis = split.axis;
      const origin = axis === "x" ? split.rect.x : split.rect.y;
      const snapped = snapResizeEdge(origin + split.cut + (axis === "x" ? delta.x : delta.y), axis === "x" ? active.snapLines.x : active.snapLines.y,
        active.startLines[axis]!, active.released[axis]);
      active.released[axis] = snapped.released;
      const cut = clampValue(snapped.value - origin, split.min, split.max);
      active.proposal = resizeSplit(active.original, split.id, split.span > 0 ? cut / split.span : .5);
      active.projection = gestureProjection(active.proposal, bounds, gap);
      const live = active.projection.splits.find(candidate => candidate.id === split.id);
      const liveEdge = live && (axis === "x" ? live.rect.x + live.cut : live.rect.y + live.cut);
      const guide = snapped.guide !== null && liveEdge !== undefined && Math.abs(liveEdge - snapped.value) <= .5
        ? snapGuidePosition(snapped.guide, "trailing", axis === "x" ? bounds.x : bounds.y, axis === "x" ? bounds.x + bounds.width : bounds.y + bounds.height, actualGap)
        : null;
      active.snap = axis === "x" ? { x: guide, y: null } : { x: null, y: guide };
    } else {
      active.snap = { x: null, y: null };
      const wasFloating = Boolean(active.original.floating[active.id]);
      const moved = wasFloating
        ? clampedFloatingRect({ ...active.rect, x: active.rect.x + delta.x, y: active.rect.y + delta.y }, bounds)
        : liftedWindowRect(active.rect, point, active.start, bounds);
      if (wasFloating) active.intent = null;
      else {
        const stageElement = current.current.stage.current;
        const routeElement = stageElement?.parentElement;
        const padding = routeElement ? getComputedStyle(routeElement) : null;
        const gutter = padding ? Math.max(...[padding.paddingTop, padding.paddingRight, padding.paddingBottom, padding.paddingLeft].map(value => Number.parseFloat(value) || 0)) : 8;
        const stageRect = stageElement?.getBoundingClientRect(), routeRect = routeElement?.getBoundingClientRect();
        const ownedBounds = stageRect && routeRect ? { x: routeRect.left - stageRect.left, y: routeRect.top - stageRect.top, width: routeRect.width, height: routeRect.height } : bounds;
        const displayed = new Map<string, WorkspaceRect>();
        if (stageRect) for (const [id, pair] of surfaces.current) {
          if (id === active.id || !pair.content.isConnected) continue;
          displayed.set(id, localRect(pair.content.getBoundingClientRect(), stageRect));
        }
        // Acquire a visible pane, then keep only its shown guide stable while it morphs.
        // The guide, layout candidate and release all share this one intent.
        active.intent = pointInRect(point, ownedBounds) ? resolveWorkspaceDropIntent(point,
          { ...active.projection, rects: displayed }, active.id, active.original.floating, bounds, active.intent, gutter) : null;
      }
      active.target = active.intent?.target ?? null;
      if (active.source) {
        active.proposal = active.target?.kind === "outer" ? dockWindow(active.original, active.id, active.target.edge, bounds, gap) : active.target
          ? insertWindow(active.original, active.source, { anchorId: active.target.windowId, direction: active.target.edge === "center" ? "auto" : active.target.edge, bounds, gap })
          : insertWindow(active.original, active.source, { bounds, gap });
      } else active.proposal = droppedWorkspace(active.original, active.id, active.target, moved, bounds, gap);
      // An unrecognized tile drop restores its arrangement; persistent floating is explicit.
      active.projection = gestureProjection(active.target ? active.proposal : active.original, bounds, gap, { id: active.id, rect: moved });
    }
    const zone = active.intent?.zoneRect;
    const snapKey = `${active.snap.x ?? ""}:${active.snap.y ?? ""}`;
    const targetKey = `${active.target?.kind ?? ""}:${active.target?.kind === "window" ? active.target.windowId : ""}:${active.target?.edge ?? ""}:${zone ? `${zone.x},${zone.y},${zone.width},${zone.height}` : ""}:${active.projection.visible.join(",")}:${snapKey}`;
    if (starting || targetKey !== active.renderedTarget) {
      active.renderedTarget = targetKey;
      const landing = active.intent && projectWorkspace(active.proposal, bounds, gap).rects.get(active.id);
      setVisual({ kind: active.kind, id: active.id, presentation: active.kind === "move" && !active.target ? active.original : active.proposal, projection: active.projection,
        snap: active.snap, guide: active.intent && landing ? { intent: active.intent, rect: landing } : null });
    } else paintDirect(active);
  }, [paintDirect]);

  const finish = useCallback((commit: boolean, final?: WorkspacePoint) => {
    const active = gesture.current;
    if (!active) return;
    if (frame.current) { cancelAnimationFrame(frame.current); frame.current = 0; }
    if (final) calculate(final);
    gesture.current = null;
    if (active.kind !== "move") releaseBodies();
    try { if (active.element.hasPointerCapture(active.pointerId)) active.element.releasePointerCapture(active.pointerId); } catch { /* Removed targets release their own capture. */ }
    if (commit && active.started && (active.kind !== "move" || active.original.floating[active.id] || active.target?.kind === "outer" || pointInRect(active.latest, current.current.bounds))) {
      completedAt.current = performance.now();
      if (active.proposal !== active.original) current.current.onCommit(active.proposal);
      current.current.onFocus(active.id);
    }
    setVisual(null);
  }, [calculate, releaseBodies]);

  useEffect(() => {
    const move = (event: PointerEvent) => {
      if (!gesture.current || event.pointerId !== gesture.current.pointerId) return;
      const point = local(event.clientX, event.clientY);
      gesture.current.latest = point;
      if (!frame.current) frame.current = requestAnimationFrame(() => { frame.current = 0; if (gesture.current) calculate(gesture.current.latest); });
    };
    const up = (event: PointerEvent) => { if (gesture.current?.pointerId === event.pointerId) finish(true, local(event.clientX, event.clientY)); };
    const cancel = () => finish(false);
    const escape = (event: KeyboardEvent) => { if (event.key === "Escape" && gesture.current) { event.preventDefault(); event.stopImmediatePropagation(); finish(false); } };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", cancel);
    window.addEventListener("blur", cancel);
    window.addEventListener("keydown", escape, true);
    return () => { window.removeEventListener("pointermove", move); window.removeEventListener("pointerup", up); window.removeEventListener("pointercancel", cancel); window.removeEventListener("blur", cancel); window.removeEventListener("keydown", escape, true); finish(false); };
  }, [calculate, finish, local]);

  useEffect(() => {
    const active = gesture.current;
    if (active && (active.original.id !== options.workspace.id || active.bounds.width !== options.bounds.width || active.bounds.height !== options.bounds.height
      || (!active.source && !options.workspace.windows[active.id] && active.kind !== "split"))) finish(false);
  }, [options.workspace.id, options.workspace.windows, options.bounds.width, options.bounds.height, finish]);

  const begin = useCallback((kind: Gesture["kind"], id: string, event: ReactPointerEvent<HTMLElement>, extra: Partial<Gesture> = {}) => {
    if (event.button !== 0 || event.isPrimary === false || gesture.current) return;
    if (kind === "move" && event.target instanceof Element && event.target.closest("button,input,textarea,[contenteditable=true]")) return;
    const { workspace, bounds, gap } = current.current;
    const point = local(event.clientX, event.clientY);
    const original = extra.original ?? workspace;
    const rect = displayedRect(id) ?? projectWorkspace(original, bounds, gap).rects.get(id) ?? { x: point.x - 100, y: point.y - 18, width: Math.min(420, bounds.width), height: Math.min(320, bounds.height) };
    const projection = projectWorkspace(original, bounds, gap);
    const startLines: { x: number | null; y: number | null } = { x: null, y: null };
    const edges: { x?: ResizeEdge; y?: ResizeEdge } = {};
    if (kind === "corner") {
      const corner = extra.corner!;
      edges.x = corner.includes("e") ? "trailing" : "leading";
      edges.y = corner.includes("s") ? "trailing" : "leading";
      startLines.x = rect.x + (corner.includes("e") ? rect.width : 0);
      startLines.y = rect.y + (corner.includes("s") ? rect.height : 0);
    } else if (kind === "split") {
      const split = extra.split!;
      const line = (split.axis === "x" ? split.rect.x : split.rect.y) + split.cut;
      if (split.axis === "x") { edges.x = "trailing"; startLines.x = line; }
      else { edges.y = "trailing"; startLines.y = line; }
    }
    const snapLines = kind === "move" ? { x: [], y: [] }
      : resizeSnapLines(projection, bounds, layoutGap(original.gaps, gap), edges, new Set(kind === "corner" ? [id] : []));
    gesture.current = { kind, id, original, start: point, latest: point, pointerId: event.pointerId, element: event.currentTarget, rect, started: false, target: null, intent: null, proposal: original,
      bounds, projection, snapLines, startLines, released: { x: false, y: false }, snap: { x: null, y: null }, bodyWidths: new Map([...projection.rects].map(([key, value]) => [key, value.width])), ...extra };
    try { event.currentTarget.setPointerCapture(event.pointerId); } catch { /* Browser-synthesized events need no capture. */ }
    if (!extra.source) current.current.onFocus(id);
    event.preventDefault();
  }, [local, displayedRect]);

  const source = useCallback((window: WorkspaceWindow, event: ReactPointerEvent<HTMLElement>) => {
    if (event.button !== 0 || gesture.current) return;
    const existing = Object.values(current.current.workspace.windows).find(candidate => sourceKey(candidate.source) === sourceKey(window.source));
    const base = current.current.workspace;
    const id = existing?.id ?? window.id;
    const original = existing ? base : { ...base, windows: { ...base.windows, [id]: window } };
    const point = local(event.clientX, event.clientY);
    const rect = existing ? displayedRect(id) ?? projectWorkspace(base, current.current.bounds, current.current.gap).rects.get(id)! : { x: point.x - 100, y: point.y - 18, width: 420, height: 320 };
    const initialRect = rect ?? { x: point.x - 100, y: point.y - 18, width: 420, height: 320 };
    gesture.current = { kind: "move", id, original, start: point, latest: point, pointerId: event.pointerId, element: event.currentTarget, rect: initialRect, started: false, target: null, intent: null, proposal: original,
      bounds: current.current.bounds, projection: projectWorkspace(original, current.current.bounds, current.current.gap), snapLines: { x: [], y: [] }, startLines: { x: null, y: null }, released: { x: false, y: false }, snap: { x: null, y: null }, bodyWidths: new Map(), source: existing ? undefined : window };
    try { event.currentTarget.setPointerCapture(event.pointerId); } catch { /* See begin. */ }
    // Do not prevent a source row's ordinary click before a drag actually starts.
  }, [local, displayedRect]);

  const presentation = visual?.presentation ?? options.workspace;
  const settledProjection = useMemo(() => projectWorkspace(options.workspace, options.bounds, options.gap), [options.workspace, options.bounds, options.gap]);
  const projection = visual?.projection ?? settledProjection;
  const cancel = useCallback(() => finish(false), [finish]);
  const justDragged = useCallback(() => performance.now() - completedAt.current < 250, []);
  const move = useCallback((id: string, event: ReactPointerEvent<HTMLElement>) => begin("move", id, event), [begin]);
  const corner = useCallback((id: string, corner: WorkspaceCorner, event: ReactPointerEvent<HTMLElement>) => begin("corner", id, event, { corner }), [begin]);
  const split = useCallback((split: SplitGeometry, event: ReactPointerEvent<HTMLElement>) => begin("split", current.current.workspace.focusedId ?? "", event, { split }), [begin]);
  const active = gesture.current;
  let cursor: string | undefined;
  if (visual && active) {
    if (active.kind === "move") cursor = "grabbing";
    else if (active.kind === "split") cursor = active.split?.axis === "x" ? "col-resize" : "row-resize";
    else {
      const axes = active.original.floating[active.id] ? ["x", "y"] : cornerBoundaries(active.original, active.id, active.corner!, options.bounds, options.gap).filter(boundary => boundary.max > boundary.min).map(boundary => boundary.axis);
      if (alignedWidthBoundary(active.original, active.id, active.corner!.includes("e") ? "right" : "left", options.bounds, options.gap)) axes.push("x");
      cursor = axes.includes("x") && axes.includes("y") ? (active.corner === "nw" || active.corner === "se" ? "nwse-resize" : "nesw-resize") : axes.includes("x") ? "ew-resize" : axes.includes("y") ? "ns-resize" : "default";
    }
  }
  return {
    projection, presentation, cursor, guide: visual?.guide ?? null, snap: visual?.snap ?? null,
    movingId: visual?.kind === "move" ? visual.id : null,
    resizing: visual !== null && visual.kind !== "move",
    active: visual !== null,
    cancel, justDragged, move, corner, split, source,
  };
}
