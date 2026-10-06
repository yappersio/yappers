// The placeholder lines of a direct conversation's timeline: DMs a newer Yappers wrote, that this
// build parked, placed among the groups by when they were written. As a call line, a placeholder
// never splits a group and waits while older messages are unloaded. Pure; `MessageTimeline`
// applies it.

import type { ConversationPlaceholderSnapshot } from "../../bridge/backend";
import type { DirectTimelineGroup } from "./calls/callTimeline";

/** One parked DM, as a group of the timeline: no author, no messages, one line. */
export interface DmPlaceholderLineGroup {
  /** `placeholder:` and the delivery id: never a message key. */
  key: string;
  /** When it was written: the line's place, day divider and time. */
  startedAtMs: number;
  placeholder: ConversationPlaceholderSnapshot;
}

export function isPlaceholderLineGroup(
  group: DirectTimelineGroup,
): group is DmPlaceholderLineGroup {
  return "placeholder" in group;
}

/** A line keeps its object while its snapshot does, so the timeline's memoised items skip it. */
const lines = new WeakMap<ConversationPlaceholderSnapshot, DmPlaceholderLineGroup>();

function lineOf(placeholder: ConversationPlaceholderSnapshot): DmPlaceholderLineGroup {
  let line = lines.get(placeholder);
  if (line === undefined) {
    line = {
      key: `placeholder:${placeholder.deliveryId}`,
      startedAtMs: placeholder.createdAtMs,
      placeholder,
    };
    lines.set(placeholder, line);
  }
  return line;
}

/**
 * `groups` (oldest first) with the placeholders' lines placed among them. `hasOlder` says older
 * messages are not loaded yet; `placeholders` come oldest written first.
 */
export function mergePlaceholderLines(
  groups: readonly DirectTimelineGroup[],
  placeholders: readonly ConversationPlaceholderSnapshot[],
  hasOlder: boolean,
): readonly DirectTimelineGroup[] {
  const oldest = groups[0]?.startedAtMs ?? null;
  const shown = hasOlder
    ? placeholders.filter((entry) => oldest !== null && entry.createdAtMs >= oldest)
    : placeholders;
  if (shown.length === 0) return groups;
  const merged: DirectTimelineGroup[] = [];
  let next = 0;
  for (const group of groups) {
    while (next < shown.length && shown[next].createdAtMs <= group.startedAtMs) {
      merged.push(lineOf(shown[next]));
      next += 1;
    }
    merged.push(group);
  }
  for (; next < shown.length; next += 1) merged.push(lineOf(shown[next]));
  return merged;
}
