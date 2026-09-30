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
// over an id array, so "computes the right neighbours at the top, middle and
// bottom of a list" is testable without mocking anything.

export interface ScopedChannelMoveNeighbors {
  afterChannelId: string | null;
  beforeChannelId: string | null;
}

/** Keeps a drag preview in the authoritative bucket: removed rows disappear and new rows join
 * at their returned position. The backend resolves equal placement keys by channel id; the UI
 * keeps that returned order rather than sorting the ids independently of their keys. */
export function scopedChannelDragOrder(
  orderedChannelIds: readonly string[],
  dragOrder: readonly string[] | null,
): string[] {
  if (dragOrder === null) return [...orderedChannelIds];
  const live = new Set(orderedChannelIds);
  const preview = dragOrder.filter((id) => live.has(id));
  const existing = new Set(preview);
  for (let index = 0; index < orderedChannelIds.length; index += 1) {
    const id = orderedChannelIds[index];
    if (existing.has(id)) continue;
    const following = orderedChannelIds.slice(index + 1).find((next) => existing.has(next));
    const target = following === undefined ? preview.length : preview.indexOf(following);
    preview.splice(target, 0, id);
    existing.add(id);
  }
  return preview;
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
