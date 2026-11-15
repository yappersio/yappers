// #142: a small system line in a direct conversation's timeline where a pin was
// set ("X pinned a message"). The host sends the newest pin time and who made
// it on every pinned message, so the line sits at the pin time and disappears
// with the pin. Pure; `MessageTimeline` applies it.

import type { ConversationMessageSnapshot } from "../../bridge/backend";

/** One pin action, as a group of the timeline: no author, no messages, one line. */
export interface DmPinLineGroup {
  /** `pin:` and the message's id and pin time: never a message key. */
  key: string;
  /** When the newest pin action was stamped: the line's place, day divider and time. */
  startedAtMs: number;
  /** Whether this account made the newest action: the line names "You" or the peer. */
  pinnedByMe: boolean;
}

export function isPinLineGroup(group: object): group is DmPinLineGroup {
  return "pinnedByMe" in group;
}

/** The menu item a row offers: pin an unpinned message, unpin a pinned one (#142). */
export function pinMenuLabel(
  pinned: boolean,
  copy: { pinMessage: string; unpinMessage: string },
): string {
  return pinned ? copy.unpinMessage : copy.pinMessage;
}

/** The pin lines of the loaded messages, oldest first. */
export function pinLinesOf(
  history: readonly ConversationMessageSnapshot[],
): DmPinLineGroup[] {
  return history
    .filter(
      (message) =>
        message.pinned === true &&
        typeof message.pinnedAtMs === "number" &&
        message.pinnedAtMs > 0,
    )
    .map((message) => ({
      key: `pin:${message.deliveryId}:${message.pinnedAtMs}`,
      startedAtMs: message.pinnedAtMs as number,
      pinnedByMe: message.pinnedByMe === true,
    }))
    .sort((left, right) => left.startedAtMs - right.startedAtMs);
}

/**
 * `groups` (oldest first) with the pin lines placed among them. `hasOlder` says older messages
 * are not loaded yet, so a line whose pin time lies before the oldest loaded message waits too.
 */
export function mergePinLines<G extends { startedAtMs: number }>(
  groups: readonly G[],
  pins: readonly DmPinLineGroup[],
  hasOlder: boolean,
): readonly (G | DmPinLineGroup)[] {
  const oldest = groups[0]?.startedAtMs ?? null;
  const shown = hasOlder ? pins.filter((pin) => oldest !== null && pin.startedAtMs >= oldest) : pins;
  if (shown.length === 0) return groups;
  const merged: (G | DmPinLineGroup)[] = [];
  let next = 0;
  for (const group of groups) {
    while (next < shown.length && shown[next]!.startedAtMs <= group.startedAtMs) {
      merged.push(shown[next]!);
      next += 1;
    }
    merged.push(group);
  }
  for (; next < shown.length; next += 1) merged.push(shown[next]!);
  return merged;
}
