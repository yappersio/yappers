import {
  MAX_WORKSPACE_WINDOWS, WORKSPACE_MIN_HEIGHT, WORKSPACE_MIN_WIDTH, WORKSPACE_PREFERRED_HEIGHT, WORKSPACE_PREFERRED_WIDTH,
  type InsertWindowOptions, type SplitGeometry, type Workspace, type WorkspaceAxis,
  type WorkspaceCorner, type WorkspaceDockEdge, type WorkspaceNode, type WorkspacePreset, type WorkspaceProjection,
  type WorkspaceRect, type WorkspaceSplit, type WorkspaceWindow,
} from "./types";
import { rectangleTree } from "./rectangleTree";

const DEFAULT_BOUNDS: WorkspaceRect = { x: 0, y: 0, width: 1200, height: 800 };
const clamp = (n: number, low: number, high: number) => Math.max(low, Math.min(high, n));
/** One CSS line: the thinnest gap that keeps both neighbours' own frames visible. */
export const WORKSPACE_MIN_GAP = 1;
export const layoutGap = (gaps: boolean, gap: number) => Math.max(gaps ? gap : 0, WORKSPACE_MIN_GAP);

export function leaves(tree: WorkspaceNode | null): string[] {
  return tree === null ? [] : typeof tree === "string" ? [tree] : [...leaves(tree.a), ...leaves(tree.b)];
}
function split(axis: WorkspaceAxis, a: WorkspaceNode, b: WorkspaceNode, ratio = .5): WorkspaceSplit {
  // Structural edits must refresh this identity too; stale leaf pairs can collide
  // with a new boundary when a former row becomes a column.
  return { id: `split:${leaves(a)[0]}:${leaves(b)[0]}`, axis, ratio, a, b };
}
export function replaceLeaf(tree: WorkspaceNode | null, id: string, replacement: WorkspaceNode): WorkspaceNode | null {
  if (tree === id) return replacement;
  if (tree === null || typeof tree === "string") return tree;
  const a = replaceLeaf(tree.a, id, replacement)!, b = replaceLeaf(tree.b, id, replacement)!;
  return a === tree.a && b === tree.b ? tree : split(tree.axis, a, b, tree.ratio);
}
function pruneLeaf(tree: WorkspaceNode | null, id: string, preserveBoundaryIds = false): WorkspaceNode | null {
  if (tree === id) return null;
  if (tree === null || typeof tree === "string") return tree;
  const a = pruneLeaf(tree.a, id, preserveBoundaryIds), b = pruneLeaf(tree.b, id, preserveBoundaryIds);
  return a === null ? b : b === null ? a : a === tree.a && b === tree.b ? tree
    : preserveBoundaryIds ? { ...tree, a, b } : split(tree.axis, a, b, tree.ratio);
}
export function removeLeaf(tree: WorkspaceNode | null, id: string): WorkspaceNode | null {
  return pruneLeaf(tree, id);
}
export function swapLeaves(tree: WorkspaceNode | null, first: string, second: string): WorkspaceNode | null {
  if (tree === first) return second;
  if (tree === second) return first;
  if (tree === null || typeof tree === "string") return tree;
  const a = swapLeaves(tree.a, first, second)!, b = swapLeaves(tree.b, first, second)!;
  return a === tree.a && b === tree.b ? tree : split(tree.axis, a, b, tree.ratio);
}
export function insertLeaf(tree: WorkspaceNode | null, id: string, anchorId: string | null, axis: WorkspaceAxis, before = false): WorkspaceNode {
  const base = removeLeaf(tree, id);
  if (base === null) return id;
  const anchor = anchorId !== null && leaves(base).includes(anchorId) ? anchorId : leaves(base).at(-1)!;
  return replaceLeaf(base, anchor, split(axis, before ? id : anchor, before ? anchor : id))!;
}
export function findSplit(tree: WorkspaceNode | null, id: string): WorkspaceSplit | null {
  if (tree === null || typeof tree === "string") return null;
  return tree.id === id ? tree : findSplit(tree.a, id) ?? findSplit(tree.b, id);
}
function mapSplit(tree: WorkspaceNode | null, id: string, change: (node: WorkspaceSplit) => WorkspaceSplit): WorkspaceNode | null {
  if (tree === null || typeof tree === "string") return tree;
  if (tree.id === id) return change(tree);
  const a = mapSplit(tree.a, id, change)!, b = mapSplit(tree.b, id, change)!;
  return a === tree.a && b === tree.b ? tree : { ...tree, a, b };
}
export function minimumSize(tree: WorkspaceNode | null, gap: number, minimumWidth = WORKSPACE_MIN_WIDTH, minimumHeight = WORKSPACE_MIN_HEIGHT): { width: number; height: number } {
  if (tree === null) return { width: 0, height: 0 };
  if (typeof tree === "string") return { width: minimumWidth, height: minimumHeight };
  const a = minimumSize(tree.a, gap, minimumWidth, minimumHeight), b = minimumSize(tree.b, gap, minimumWidth, minimumHeight);
  return tree.axis === "x"
    ? { width: a.width + b.width + gap, height: Math.max(a.height, b.height) }
    : { width: Math.max(a.width, b.width), height: a.height + b.height + gap };
}
export function clampFloating(rect: WorkspaceRect, bounds: WorkspaceRect): WorkspaceRect {
  const width = clamp(rect.width, Math.min(WORKSPACE_MIN_WIDTH, bounds.width), bounds.width);
  const height = clamp(rect.height, Math.min(WORKSPACE_MIN_HEIGHT, bounds.height), bounds.height);
  return { x: clamp(rect.x, bounds.x, bounds.x + bounds.width - width), y: clamp(rect.y, bounds.y, bounds.y + bounds.height - height), width, height };
}
function divide(tree: WorkspaceNode | null, rect: WorkspaceRect, gap: number, projection: WorkspaceProjection, minimum: { width: number; height: number }): void {
  if (tree === null) return;
  if (typeof tree === "string") { projection.rects.set(tree, rect); return; }
  const a = minimumSize(tree.a, gap, minimum.width, minimum.height), b = minimumSize(tree.b, gap, minimum.width, minimum.height);
  const span = Math.max(0, (tree.axis === "x" ? rect.width : rect.height) - gap);
  const min = tree.axis === "x" ? a.width : a.height;
  const max = span - (tree.axis === "x" ? b.width : b.height);
  const cut = max >= min ? clamp(span * tree.ratio, min, max) : span * clamp(tree.ratio, .05, .95);
  const first = { ...rect }, second = { ...rect };
  if (tree.axis === "x") { first.width = cut; second.x += cut + gap; second.width = Math.max(0, span - cut); }
  else { first.height = cut; second.y += cut + gap; second.height = Math.max(0, span - cut); }
  projection.splits.push({ id: tree.id, axis: tree.axis, rect, span, cut, min, max, ratio: span > 0 ? cut / span : .5 });
  divide(tree.a, first, gap, projection, minimum); divide(tree.b, second, gap, projection, minimum);
}
/** Full desired geometry. Use projectWorkspace for actual readable presentation. */
export function solveWorkspace(workspace: Workspace, bounds: WorkspaceRect, gap: number): WorkspaceProjection {
  const result: WorkspaceProjection = { rects: new Map(), splits: [], parked: [], visible: [] };
  const actualGap = layoutGap(workspace.gaps, gap);
  divide(workspace.root, bounds, actualGap, result, { width: WORKSPACE_MIN_WIDTH, height: WORKSPACE_MIN_HEIGHT });
  for (const [id, rect] of Object.entries(workspace.floating)) result.rects.set(id, clampFloating(rect, bounds));
  result.visible = [...result.rects.keys()];
  return result;
}
/** Park only the presentation; the persisted tree and source membership never shrink. */
export function projectWorkspace(workspace: Workspace, bounds: WorkspaceRect, gap: number): WorkspaceProjection {
  const parked: string[] = [];
  let root = workspace.root;
  const actualGap = layoutGap(workspace.gaps, gap);
  while (root !== null) {
    const ids = leaves(root), size = minimumSize(root, actualGap);
    if (ids.length <= 1 || (size.width <= bounds.width && size.height <= bounds.height)) break;
    const id = [...ids].reverse().find(candidate => candidate !== workspace.focusedId) ?? ids.at(-1)!;
    // Parking changes presentation only; visible handles still address the stored boundary.
    root = pruneLeaf(root, id, true); parked.push(id);
  }
  return { ...solveWorkspace({ ...workspace, root }, bounds, gap), parked };
}
/** Any intentional arrangement edit adopts the displayed arrangement. */
export function withoutPromotion(workspace: Workspace): Workspace {
  if (workspace.promoted === undefined) return workspace;
  const { promoted: _promoted, ...rest } = workspace;
  return rest;
}
export function chooseInsertAxis(rect: WorkspaceRect, direction: InsertWindowOptions["direction"] = "auto", gap = 8): WorkspaceAxis {
  if (direction === "horizontal" || direction === "left" || direction === "right") return "x";
  if (direction === "vertical" || direction === "top" || direction === "bottom") return "y";
  let axis: WorkspaceAxis = rect.width >= rect.height ? "x" : "y";
  const fitsX = rect.width >= WORKSPACE_PREFERRED_WIDTH * 2 + gap, fitsY = rect.height >= WORKSPACE_PREFERRED_HEIGHT * 2 + gap;
  if (axis === "x" && !fitsX && fitsY) axis = "y";
  else if (axis === "y" && !fitsY && fitsX) axis = "x";
  return axis;
}
function axisItems(tree: WorkspaceNode, axis: WorkspaceAxis): WorkspaceNode[] {
  return typeof tree !== "string" && tree.axis === axis ? [...axisItems(tree.a, axis), ...axisItems(tree.b, axis)] : [tree];
}
/** A horizontal insertion neighbors the whole column; a vertical insertion joins its row run. */
function insertionRun(tree: WorkspaceNode, anchor: string, axis: WorkspaceAxis): WorkspaceNode {
  const path = ancestors(tree, anchor) ?? [];
  let run: WorkspaceNode = anchor, at = path.length - 1;
  if (axis === "x") while (at >= 0 && path[at].axis === "y") run = path[at--];
  while (at >= 0 && path[at].axis === axis) run = path[at--];
  return run;
}
function replaceNode(tree: WorkspaceNode, target: WorkspaceNode, replacement: WorkspaceNode): WorkspaceNode {
  if (tree === target) return replacement;
  if (typeof tree === "string") return tree;
  const a = replaceNode(tree.a, target, replacement), b = replaceNode(tree.b, target, replacement);
  return a === tree.a && b === tree.b ? tree : split(tree.axis, a, b, tree.ratio);
}
function equalizedRun(nodes: WorkspaceNode[], axis: WorkspaceAxis, extent: number, gap: number): WorkspaceNode {
  if (nodes.length === 1) return nodes[0];
  const share = Math.max(0, extent - gap * (nodes.length - 1)) / nodes.length;
  const ratio = extent > gap ? share / (extent - gap) : 1 / nodes.length;
  return split(axis, nodes[0], equalizedRun(nodes.slice(1), axis, Math.max(0, extent - share - gap), gap), clamp(ratio, .01, .99));
}
function insertInRun(workspace: Workspace, id: string, anchorId: string | null, axis: WorkspaceAxis, before: boolean, bounds: WorkspaceRect, gap: number): WorkspaceNode {
  const root = removeLeaf(workspace.root, id);
  if (root === null) return id;
  const anchor = anchorId && leaves(root).includes(anchorId) ? anchorId : leaves(root).at(-1)!;
  const run = insertionRun(root, anchor, axis), items = axisItems(run, axis);
  const index = items.findIndex(item => leaves(item).includes(anchor));
  const rectangles = solveWorkspace({ ...workspace, root, floating: {} }, bounds, gap).rects;
  const runRects = leaves(run).map(key => rectangles.get(key)!);
  const extent = axis === "x" ? Math.max(...runRects.map(rect => rect.x + rect.width)) - Math.min(...runRects.map(rect => rect.x))
    : Math.max(...runRects.map(rect => rect.y + rect.height)) - Math.min(...runRects.map(rect => rect.y));
  items.splice(index + (before ? 0 : 1), 0, id);
  return replaceNode(root, run, equalizedRun(items, axis, extent, layoutGap(workspace.gaps, gap)));
}
/** Explicit stage-edge docking creates a whole outer column/row, never a split inside a leaf. */
export function dockWindow(workspace: Workspace, id: string, edge: WorkspaceDockEdge, bounds: WorkspaceRect = DEFAULT_BOUNDS, gap = 8): Workspace {
  if (!workspace.windows[id]) return workspace;
  const base = withoutPromotion(workspace), root = removeLeaf(base.root, id), floating = { ...base.floating };
  delete floating[id];
  const axis = edge === "left" || edge === "right" ? "x" : "y";
  const items = root === null ? [] : axisItems(root, axis);
  if (edge === "left" || edge === "top") items.unshift(id); else items.push(id);
  return { ...base, root: equalizedRun(items, axis, axis === "x" ? bounds.width : bounds.height, layoutGap(base.gaps, gap)), floating, focusedId: id };
}
export function insertWindow(workspace: Workspace, window: WorkspaceWindow, options: InsertWindowOptions = {}): Workspace {
  if (workspace.windows[window.id] === undefined && Object.keys(workspace.windows).length >= MAX_WORKSPACE_WINDOWS) return workspace;
  const base = withoutPromotion(workspace), bounds = options.bounds ?? DEFAULT_BOUNDS, gap = options.gap ?? 8;
  const tiled = leaves(base.root).filter(id => id !== window.id);
  const anchor = options.anchorId && tiled.includes(options.anchorId) ? options.anchorId : tiled.includes(base.focusedId ?? "") ? base.focusedId! : tiled.at(-1) ?? null;
  const projected = projectWorkspace(base, bounds, gap);
  const rect = anchor === null ? bounds : projected.rects.get(anchor) ?? bounds;
  const axis = chooseInsertAxis(rect, options.direction, layoutGap(base.gaps, gap));
  const floating = { ...base.floating }; delete floating[window.id];
  let next: Workspace = { ...base, windows: { ...base.windows, [window.id]: window }, floating, focusedId: window.id,
    root: insertInRun(base, window.id, anchor, axis, options.direction === "left" || options.direction === "top", bounds, gap) };
  if (base.mode === "master" && options.anchorId === undefined && options.direction === undefined) {
    const ids = leaves(next.root);
    next = { ...next, root: ids.length > 1 ? split("x", ids[0], chain(ids.slice(1), "y")!, .6) : ids[0] ?? null };
  }
  return next;
}
export function removeWindow(workspace: Workspace, id: string): Workspace {
  if (workspace.windows[id] === undefined) return workspace;
  const base = withoutPromotion(workspace), windows = { ...base.windows }, floating = { ...base.floating };
  delete windows[id]; delete floating[id];
  const root = removeLeaf(base.root, id);
  return { ...base, windows, floating, root, focusedId: base.focusedId === id ? leaves(root)[0] ?? Object.keys(floating)[0] ?? null : base.focusedId };
}
export function swapWindows(workspace: Workspace, first: string, second: string): Workspace {
  if (first === second || !workspace.windows[first] || !workspace.windows[second]) return workspace;
  const base = withoutPromotion(workspace), floating = { ...base.floating }, a = floating[first], b = floating[second];
  delete floating[first]; delete floating[second];
  if (a) floating[second] = a; if (b) floating[first] = b;
  return { ...base, root: swapLeaves(base.root, first, second), floating };
}
export function toggleFloating(workspace: Workspace, id: string, bounds: WorkspaceRect = DEFAULT_BOUNDS): Workspace {
  if (!workspace.windows[id]) return workspace;
  const base = withoutPromotion(workspace);
  if (base.floating[id]) return insertWindow(base, base.windows[id], { bounds });
  const width = Math.min(420, bounds.width), height = Math.min(360, bounds.height);
  return { ...base, root: removeLeaf(base.root, id), focusedId: id, floating: { ...base.floating,
    [id]: clampFloating({ x: bounds.x + (bounds.width - width) / 2, y: bounds.y + (bounds.height - height) / 2, width, height }, bounds) } };
}
export function setFloatingRect(workspace: Workspace, id: string, rect: WorkspaceRect, bounds: WorkspaceRect): Workspace {
  if (!workspace.windows[id]) return workspace;
  return { ...withoutPromotion(workspace), root: removeLeaf(workspace.root, id), floating: { ...workspace.floating, [id]: clampFloating(rect, bounds) }, focusedId: id };
}
export function resizeSplit(workspace: Workspace, splitId: string, ratio: number): Workspace {
  if (!Number.isFinite(ratio) || !findSplit(workspace.root, splitId)) return workspace;
  return { ...withoutPromotion(workspace), root: mapSplit(workspace.root, splitId, node => ({ ...node, ratio: clamp(ratio, .01, .99) })) };
}
function ancestors(tree: WorkspaceNode | null, id: string, path: WorkspaceSplit[] = []): WorkspaceSplit[] | null {
  if (tree === id) return path;
  if (tree === null || typeof tree === "string") return null;
  return ancestors(tree.a, id, [...path, tree]) ?? ancestors(tree.b, id, [...path, tree]);
}
export function cornerBoundaries(workspace: Workspace, id: string, corner: WorkspaceCorner, bounds: WorkspaceRect, gap: number): SplitGeometry[] {
  const path = [...(ancestors(workspace.root, id) ?? [])].reverse(), projection = projectWorkspace(workspace, bounds, gap);
  return (["x", "y"] as const).flatMap(axis => {
    const positive = axis === "x" ? corner.includes("e") : corner.includes("s");
    const ancestor = path.find(node => node.axis === axis && leaves(positive ? node.a : node.b).includes(id) && projection.splits.some(s => s.id === node.id));
    const geometry = ancestor && projection.splits.find(s => s.id === ancestor.id);
    return geometry ? [geometry] : [];
  });
}
export interface AlignedWidthBoundary { neighborId: string; rect: WorkspaceRect; minDelta: number; maxDelta: number }
/** An equal-height side neighbor can fill a width change without changing other rows. */
export function alignedWidthBoundary(workspace: Workspace, id: string, side: "left" | "right", bounds: WorkspaceRect, gap = 8): AlignedWidthBoundary | null {
  if (workspace.floating[id]) return null;
  const projection = projectWorkspace(workspace, bounds, gap), rect = projection.rects.get(id), actualGap = layoutGap(workspace.gaps, gap);
  if (!rect || projection.parked.length) return null;
  for (const neighborId of leaves(workspace.root)) {
    if (neighborId === id) continue;
    const other = projection.rects.get(neighborId)!;
    if (Math.abs(other.y - rect.y) > .001 || Math.abs(other.height - rect.height) > .001) continue;
    const left = side === "right" ? rect : other, right = side === "right" ? other : rect;
    if (Math.abs(left.x + left.width + actualGap - right.x) > .001) continue;
    const minDelta = WORKSPACE_MIN_WIDTH - left.width, maxDelta = right.width - WORKSPACE_MIN_WIDTH;
    if (maxDelta - minDelta <= .001) return null;
    const pair = { neighborId, rect: { x: left.x, y: rect.y, width: left.width + actualGap + right.width, height: rect.height }, minDelta, maxDelta };
    const probe = maxDelta > .001 ? Math.min(1, maxDelta) : Math.max(-1, minDelta);
    if (widthPairTree(workspace, projection, id, side, pair, probe, bounds, actualGap) !== null) return pair;
  }
  return null;
}
function widthPairTree(workspace: Workspace, projection: WorkspaceProjection, id: string, side: "left" | "right", pair: AlignedWidthBoundary, delta: number, bounds: WorkspaceRect, gap: number): WorkspaceNode | null {
  const rectangles = new Map(leaves(workspace.root).map(key => [key, projection.rects.get(key)!]));
  const leftId = side === "right" ? id : pair.neighborId, rightId = side === "right" ? pair.neighborId : id;
  const left = rectangles.get(leftId)!, right = rectangles.get(rightId)!;
  rectangles.set(leftId, { ...left, width: left.width + delta });
  rectangles.set(rightId, { ...right, x: right.x + delta, width: right.width - delta });
  return rectangleTree(rectangles, bounds, gap);
}
function resizeAlignedWidth(workspace: Workspace, id: string, side: "left" | "right", delta: number, bounds: WorkspaceRect, gap: number): Workspace | null {
  const pair = alignedWidthBoundary(workspace, id, side, bounds, gap);
  if (!pair) return null;
  const distance = clamp(delta, pair.minDelta, pair.maxDelta);
  if (Math.abs(distance) < .001) return workspace;
  const root = widthPairTree(workspace, projectWorkspace(workspace, bounds, gap), id, side, pair, distance, bounds, layoutGap(workspace.gaps, gap));
  return root === null ? null : { ...withoutPromotion(workspace), root };
}
export function resizeCorner(workspace: Workspace, id: string, corner: WorkspaceCorner, delta: { x: number; y: number }, bounds: WorkspaceRect, gap = 8): Workspace {
  if (!workspace.windows[id] || !Number.isFinite(delta.x) || !Number.isFinite(delta.y)) return workspace;
  const rect = workspace.floating[id];
  if (rect) {
    let left = rect.x, top = rect.y, right = rect.x + rect.width, bottom = rect.y + rect.height;
    const minW = Math.min(WORKSPACE_MIN_WIDTH, bounds.width), minH = Math.min(WORKSPACE_MIN_HEIGHT, bounds.height);
    if (corner.includes("w")) left = clamp(left + delta.x, bounds.x, right - minW);
    else right = clamp(right + delta.x, left + minW, bounds.x + bounds.width);
    if (corner.includes("n")) top = clamp(top + delta.y, bounds.y, bottom - minH);
    else bottom = clamp(bottom + delta.y, top + minH, bounds.y + bounds.height);
    return setFloatingRect(workspace, id, { x: left, y: top, width: right - left, height: bottom - top }, bounds);
  }
  const localWidth = delta.x === 0 ? workspace : resizeAlignedWidth(workspace, id, corner.includes("e") ? "right" : "left", delta.x, bounds, gap);
  let next = localWidth ?? workspace;
  const boundaries = cornerBoundaries(next, id, corner, bounds, gap);
  for (const boundary of boundaries) {
    if ((boundary.axis === "x" && localWidth !== null) || (boundary.axis === "y" && delta.y === 0)) continue;
    if (boundary.span <= 0 || boundary.max < boundary.min) continue;
    const cut = clamp(boundary.cut + (boundary.axis === "x" ? delta.x : delta.y), boundary.min, boundary.max);
    next = resizeSplit(next, boundary.id, cut / boundary.span);
  }
  return next === workspace ? workspace : { ...next, focusedId: id };
}
export function chain(nodes: WorkspaceNode[], axis: WorkspaceAxis): WorkspaceNode | null {
  return nodes.length === 0 ? null : nodes.length === 1 ? nodes[0] : split(axis, nodes[0], chain(nodes.slice(1), axis)!, 1 / nodes.length);
}
/** Pick a balanced column/row tree that fits the supplied region when one exists. */
function balanced(ids: string[], rect: WorkspaceRect, gap: number): WorkspaceNode | null {
  if (!ids.length) return null;
  let best: { root: WorkspaceNode; score: number } | null = null;
  for (let columns = 1; columns <= ids.length; columns++) {
    const roots: WorkspaceNode[] = []; let at = 0;
    for (let column = 0; column < columns; column++) {
      const count = Math.ceil((ids.length - at) / (columns - column));
      roots.push(chain(ids.slice(at, at + count), "y")!); at += count;
    }
    const root = chain(roots, "x")!, size = minimumSize(root, gap, WORKSPACE_PREFERRED_WIDTH, WORKSPACE_PREFERRED_HEIGHT);
    const overflow = Math.max(0, size.width - rect.width) + Math.max(0, size.height - rect.height);
    const rows = Math.ceil(ids.length / columns);
    const score = overflow * 1000 + Math.abs(Math.log(Math.max(1, rect.width / columns) / Math.max(1, rect.height / rows) / 1.5));
    if (!best || score < best.score) best = { root, score };
  }
  return best!.root;
}
export function applyPreset(workspace: Workspace, preset: WorkspacePreset, bounds: WorkspaceRect = DEFAULT_BOUNDS, gap = 8): Workspace {
  const base = withoutPromotion(workspace), ids = [...leaves(base.root), ...Object.keys(base.floating)];
  let root: WorkspaceNode | null;
  if (preset === "master") root = ids.length > 1 ? split("x", ids[0], balanced(ids.slice(1), { ...bounds, width: bounds.width * .4 }, layoutGap(base.gaps, gap))!, .6) : ids[0] ?? null;
  else if (preset === "columns") root = chain(ids, "x");
  else if (preset === "balanced") root = balanced(ids, bounds, layoutGap(base.gaps, gap));
  else { root = ids[0] ?? null; for (let i = 1; i < ids.length; i++) root = insertLeaf(root, ids[i], ids[i - 1], i % 2 ? "x" : "y"); }
  return { ...base, root, floating: {}, mode: preset === "master" ? "master" : "dwindle" };
}
export function restorePromotion(workspace: Workspace): Workspace {
  if (!workspace.promoted) return workspace;
  const { promoted, ...base } = workspace;
  return { ...base, ...promoted.previous };
}
/** Returns the input unchanged if enlarging would hide any currently visible neighbor. */
export function promoteWindow(workspace: Workspace, id: string, bounds: WorkspaceRect = DEFAULT_BOUNDS, gap = 8): Workspace {
  if (!workspace.windows[id]) return workspace;
  if (workspace.promoted?.id === id) return restorePromotion(workspace);
  const before = workspace.promoted?.previous ?? { root: workspace.root, floating: workspace.floating, mode: workspace.mode };
  const visibleBefore = projectWorkspace(workspace, bounds, gap).visible;
  const ids = [...leaves(workspace.root), ...Object.keys(workspace.floating)].filter(candidate => candidate !== id);
  if (!ids.length) return workspace;
  const actualGap = layoutGap(workspace.gaps, gap);
  for (const axis of ["x", "y"] as const) for (const ratio of [.6, .55, .5]) {
    const region = { ...bounds, ...(axis === "x" ? { width: (bounds.width - actualGap) * (1 - ratio) } : { height: (bounds.height - actualGap) * (1 - ratio) }) };
    const root = split(axis, id, balanced(ids, region, actualGap)!, ratio);
    const candidate: Workspace = { ...workspace, root, floating: {}, focusedId: id, mode: "dwindle", promoted: { id, previous: before } };
    const projection = projectWorkspace(candidate, bounds, gap);
    if (visibleBefore.every(windowId => projection.rects.has(windowId))) return candidate;
  }
  return workspace;
}

/** Model identity checks are shared by persistence and mutation tests. */
export function workspaceInvariant(workspace: Workspace): boolean {
  const tiled = leaves(workspace.root), floats = Object.keys(workspace.floating), all = [...tiled, ...floats];
  return all.length <= MAX_WORKSPACE_WINDOWS && new Set(all).size === all.length && all.length === Object.keys(workspace.windows).length
    && all.every(id => workspace.windows[id]?.id === id) && (workspace.focusedId === null || workspace.windows[workspace.focusedId] !== undefined);
}
