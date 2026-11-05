// Pure neighbour-id math for `scopedMoveChannel` (ADR 0055 plan slice
// S7b2c, brief item 5). `scoped_move_channel`'s own `afterChannelId`/
// `beforeChannelId` name a channel's new neighbours within its destination
// category bucket (`ScopedChannelNeighbors` in
// `state/scoped_space_settings.rs`) rather than an absolute index, so every
// caller here works from the bucket's current ordered channel-id list --
// exactly what `groupScopedChannels` (`scopedSpaceViewModel.ts`) already
// produces per category for the sidebar -- and computes which two ids would
// flank the moved channel at its intended position.
//
// No React, no store or bridge imports: everything here is a plain function
// over an id array (or, for a drag's drop target, over the list's measured
// rows), so "computes the right neighbours at the top, middle and bottom of a
// list" is testable without mocking anything.

export interface ScopedChannelMoveNeighbors {
  afterChannelId: string | null;
  beforeChannelId: string | null;
}

/**
 * The after/before neighbour ids for placing `channelId` at `targetIndex` of
 * `orderedChannelIds` -- the destination bucket's current order, which may
 * or may not already contain `channelId` (moving within one category always
 * does; moving to a different, or newly created, category never does).
 * `targetIndex` is clamped to the list's own bounds once `channelId` is
 * removed from it, so index `0` always means "first" and the list's own
 * length always means "last" regardless of where `channelId` started.
 */
export function scopedChannelMoveNeighbors(
  orderedChannelIds: readonly string[],
  channelId: string,
  targetIndex: number,
): ScopedChannelMoveNeighbors {
  const withoutMoving = orderedChannelIds.filter((id) => id !== channelId);
  const clampedIndex = Math.max(0, Math.min(targetIndex, withoutMoving.length));
  const beforeChannelId = withoutMoving[clampedIndex] ?? null;
  const afterChannelId = clampedIndex > 0 ? (withoutMoving[clampedIndex - 1] ?? null) : null;
  return { afterChannelId, beforeChannelId };
}

/** Appends `channelId` to the end of a destination category's current channel order -- the neighbours for a plain "move to category" action with no more specific target position. */
export function scopedChannelMoveToCategoryNeighbors(
  destinationOrderedChannelIds: readonly string[],
  channelId: string,
): ScopedChannelMoveNeighbors {
  return scopedChannelMoveNeighbors(
    destinationOrderedChannelIds,
    channelId,
    destinationOrderedChannelIds.length,
  );
}

/** Neighbours for swapping `channelId` one position earlier in its own bucket's order, or `null` when it is already first (nothing to do -- the caller disables its "move up" control in that case rather than issuing a no-op command). */
export function scopedChannelMoveUpNeighbors(
  orderedChannelIds: readonly string[],
  channelId: string,
): ScopedChannelMoveNeighbors | null {
  const currentIndex = orderedChannelIds.indexOf(channelId);
  if (currentIndex <= 0) return null;
  return scopedChannelMoveNeighbors(orderedChannelIds, channelId, currentIndex - 1);
}

/** Neighbours for swapping `channelId` one position later in its own bucket's order, or `null` when it is already last. */
export function scopedChannelMoveDownNeighbors(
  orderedChannelIds: readonly string[],
  channelId: string,
): ScopedChannelMoveNeighbors | null {
  const currentIndex = orderedChannelIds.indexOf(channelId);
  if (currentIndex === -1 || currentIndex >= orderedChannelIds.length - 1) return null;
  return scopedChannelMoveNeighbors(orderedChannelIds, channelId, currentIndex + 1);
}

/** One category of the drawn list, as a drag measures it (viewport pixels, top to bottom). */
export interface ScopedChannelDropZone {
  categoryId: string | null;
  top: number;
  bottom: number;
  /** Whether the category is open; a folded one draws no rows. */
  open: boolean;
  /** The category's drawn rows, top to bottom. */
  rows: readonly { channelId: string; top: number; bottom: number }[];
}

/** Where a dragged channel would land. */
export interface ScopedChannelDropTarget {
  categoryId: string | null;
  /** Its index among the category's other channels; `Infinity` is the end of a folded category. */
  index: number;
  /** The viewport y of the drop line, or `null` where the whole folded category is the target. */
  lineY: number | null;
}

/**
 * Where `draggedId`, held at viewport height `y`, would land: in the category
 * nearest `y` (the one under it, else the closest across a gap), before the
 * first of its other rows whose middle is below `y`. A folded category takes
 * the channel at its end. `null` when the list draws no category.
 */
export function scopedChannelDropTarget(
  zones: readonly ScopedChannelDropZone[],
  y: number,
  draggedId: string,
): ScopedChannelDropTarget | null {
  let zone: ScopedChannelDropZone | null = null;
  let nearest = Number.POSITIVE_INFINITY;
  for (const candidate of zones) {
    const distance =
      y < candidate.top ? candidate.top - y : y > candidate.bottom ? y - candidate.bottom : 0;
    if (distance < nearest) {
      nearest = distance;
      zone = candidate;
    }
  }
  if (zone === null) return null;
  if (!zone.open) return { categoryId: zone.categoryId, index: Number.POSITIVE_INFINITY, lineY: null };
  const rows = zone.rows.filter((row) => row.channelId !== draggedId);
  const index = rows.filter((row) => (row.top + row.bottom) / 2 < y).length;
  const lineY =
    rows.length === 0
      ? zone.bottom
      : index < rows.length
        ? rows[index].top
        : rows[rows.length - 1].bottom;
  return { categoryId: zone.categoryId, index, lineY };
}
