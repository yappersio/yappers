import { bottomTop, type ScrollMetrics, type StickState, type TailMark } from "../stickToBottom";
import type { ReaderAnchor } from "../timelineWindow";

export interface ReadingPosition {
  stick: StickState;
  anchor: ReaderAnchor | null;
  offset: number | null;
  tail: TailMark | null;
  hasNewer: boolean;
}

// A replacement tree renders before the old tree's cleanup. Save on scroll and commit,
// not on unmount. Keep only identifiers and numbers, scoped by account and surface.
const positions = new Map<string, ReadingPosition>();

export function readingPosition(scope?: string) {
  return scope === undefined ? undefined : positions.get(scope);
}

export function rememberPosition(scope: string, position: ReadingPosition) {
  positions.delete(scope);
  if (!position.stick.pinned) positions.set(scope, position);
  const oldest = positions.keys().next();
  if (positions.size > 64 && !oldest.done) positions.delete(oldest.value);
}

/** Wait for real geometry. A clamped empty window must never become a reader scroll. */
export function restoredTop(metrics: ScrollMetrics, count: number, stick: StickState, rowDrift: number | null) {
  if (!count || metrics.clientHeight <= 0 || metrics.scrollHeight <= 0) return null;
  const bottom = bottomTop(metrics);
  if (stick.pinned) return bottom;
  if (bottom === 0 && stick.lastTop > 0) return null;
  const target = rowDrift === null ? stick.lastTop : metrics.scrollTop + rowDrift;
  return Math.min(bottom, Math.max(0, target));
}
