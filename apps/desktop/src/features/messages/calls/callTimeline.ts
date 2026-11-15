// The call lines of a direct conversation's timeline: this device's finished calls with the
// friend, placed among the message groups by when they ended. A line never splits a group, so it
// sits before the first group that started after the call ended. While older messages are still
// unloaded, calls older than the oldest loaded message wait too, so the timeline never shows a
// call above a history it has not reached. Pure; `MessageTimeline` applies it.

import type { DmCallLogEntry } from "../../../bridge/dmCallsBridge";
import type { DirectMessageGroup } from "../messagesTimelineAdapter";
import type { DmPinLineGroup } from "../pinTimeline";
import type { DmPlaceholderLineGroup } from "../placeholderTimeline";

/** One call, as a group of the timeline: no author, no messages, one line. */
export interface DmCallLineGroup {
  /** `call:` and the call id: never a message key. */
  key: string;
  /** When the call ended: the line's place, day divider and time. */
  startedAtMs: number;
  call: DmCallLogEntry;
}

export type DirectTimelineGroup =
  | DirectMessageGroup
  | DmCallLineGroup
  | DmPlaceholderLineGroup
  | DmPinLineGroup;

/** A call's, a pin's or a parked DM's line: no author and no messages. */
export function isLineGroup(
  group: DirectTimelineGroup,
): group is DmCallLineGroup | DmPlaceholderLineGroup | DmPinLineGroup {
  return !("messages" in group);
}

export function isCallLineGroup(group: DirectTimelineGroup): group is DmCallLineGroup {
  return "call" in group;
}

/** A line keeps its object while its entry does, so the timeline's memoised items skip it. */
const lines = new WeakMap<DmCallLogEntry, DmCallLineGroup>();

function lineOf(entry: DmCallLogEntry): DmCallLineGroup {
  let line = lines.get(entry);
  if (line === undefined) {
    line = { key: `call:${entry.callId}`, startedAtMs: entry.endedAtMs, call: entry };
    lines.set(entry, line);
  }
  return line;
}

/**
 * `groups` (oldest first) with the calls' lines placed among them. `hasOlder` says older
 * messages are not loaded yet; `calls` come oldest first, as the log keeps them.
 */
export function mergeCallLines(
  groups: readonly DirectMessageGroup[],
  calls: readonly DmCallLogEntry[],
  hasOlder: boolean,
): readonly DirectTimelineGroup[] {
  const oldest = groups[0]?.startedAtMs ?? null;
  const shown = hasOlder
    ? calls.filter((entry) => oldest !== null && entry.endedAtMs >= oldest)
    : calls;
  if (shown.length === 0) return groups;
  const merged: DirectTimelineGroup[] = [];
  let next = 0;
  for (const group of groups) {
    while (next < shown.length && shown[next].endedAtMs <= group.startedAtMs) {
      merged.push(lineOf(shown[next]));
      next += 1;
    }
    merged.push(group);
  }
  for (; next < shown.length; next += 1) merged.push(lineOf(shown[next]));
  return merged;
}
