import type { DropZone } from "./switcherDrag";

export interface DropRect { left: number; right: number; top: number; bottom: number }
export interface GapCandidate<T> { value: T; rect: DropRect; clip?: DropRect; excluded?: boolean }
export type GapDrop<T> = { kind: "gap"; value: T; side: "before" | "after" } | { kind: "occupied" } | { kind: "empty" };

/** Only the space between adjacent visible items is an insertion gap, never an onto/folder drop. */
export function gapDropAt<T>(candidates: readonly GapCandidate<T>[], point: { x: number; y: number }, vertical: boolean): GapDrop<T> {
  const valid = (r: DropRect) => [r.left, r.right, r.top, r.bottom].every(Number.isFinite) && r.right > r.left && r.bottom > r.top;
  const lead = (r: DropRect) => vertical ? r.top : r.left;
  const trail = (r: DropRect) => vertical ? r.bottom : r.right;
  const crossLead = (r: DropRect) => vertical ? r.left : r.top;
  const crossTrail = (r: DropRect) => vertical ? r.right : r.bottom;
  const axis = vertical ? point.y : point.x, across = vertical ? point.x : point.y;
  if (!Number.isFinite(axis) || !Number.isFinite(across)) return { kind: "occupied" };
  const raw = candidates.filter((candidate) => valid(candidate.rect));
  if (raw.some((candidate) => candidate.excluded && point.x >= candidate.rect.left && point.x <= candidate.rect.right &&
    point.y >= candidate.rect.top && point.y <= candidate.rect.bottom)) return { kind: "occupied" };
  const visible = raw.filter((candidate) => !candidate.excluded).map((candidate) => {
    const clip = candidate.clip;
    return { ...candidate, visible: clip === undefined ? candidate.rect : {
      left: Math.max(candidate.rect.left, clip.left), right: Math.min(candidate.rect.right, clip.right),
      top: Math.max(candidate.rect.top, clip.top), bottom: Math.min(candidate.rect.bottom, clip.bottom),
    } };
  }).filter((candidate) => valid(candidate.visible)).sort((a, b) => lead(a.visible) - lead(b.visible));
  const insideClip = (candidate: GapCandidate<T>) => candidate.clip === undefined ||
    (point.x >= candidate.clip.left && point.x <= candidate.clip.right && point.y >= candidate.clip.top && point.y <= candidate.clip.bottom);
  for (let index = 1; index < visible.length; index++) {
    const before = visible[index - 1], after = visible[index];
    const start = trail(before.visible), end = lead(after.visible);
    if (end <= start || axis < start || axis > end) continue;
    if (!insideClip(before) || !insideClip(after) ||
      across < Math.max(crossLead(before.visible), crossLead(after.visible)) ||
      across > Math.min(crossTrail(before.visible), crossTrail(after.visible))) return { kind: "occupied" };
    // At the exact midpoint use the next item's leading edge. The marker describes that same placement.
    return axis - start < end - axis ? { kind: "gap", value: before.value, side: "after" } :
      { kind: "gap", value: after.value, side: "before" };
  }
  // A cross-axis miss, a hidden/far item's span, or a clipped internal gap must not silently append.
  return raw.length > 0 && axis >= Math.min(...raw.map((candidate) => lead(candidate.rect))) &&
    axis <= Math.max(...raw.map((candidate) => trail(candidate.rect))) ? { kind: "occupied" } : { kind: "empty" };
}

/** A separate owned marker follows the item's frame; it never replaces that frame's shadow. */
export function dropMarkerBox(rect: DropRect, zone: DropZone, vertical: boolean) {
  if (zone === "onto") return { x: rect.left, y: rect.top, width: rect.right - rect.left, height: rect.bottom - rect.top };
  if (vertical) return { x: rect.left, y: zone === "before" ? rect.top - 4 : rect.bottom + 1, width: rect.right - rect.left, height: 3 };
  return { x: zone === "before" ? rect.left - 4 : rect.right + 1, y: rect.top, width: 3, height: rect.bottom - rect.top };
}
