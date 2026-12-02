// Owner-approved activity status (2026-11-30): the bounded display name a
// member shares ("Counter-Strike 2", "Song", "Visual Studio Code") and its
// kind. The raw process list never reaches the webview; this is the same
// value the signed presence extension carries.

import { BridgeValidationError } from "../../bridge/commandErrors";
import {
  assertClosedValue,
  assertNonEmptyString,
  assertSafeCount,
  exactKeys,
  record,
} from "../../bridge/scopedValidation";

export const PRESENCE_ACTIVITY_KINDS = ["playing", "listening", "using"] as const;
export type PresenceActivityKind = (typeof PRESENCE_ACTIVITY_KINDS)[number];

export interface PresenceActivity {
  kind: PresenceActivityKind;
  /** At most 96 UTF-8 bytes; already bounded and validated by the backend. */
  name: string;
  startedAtMs: number | null;
}

export interface ActivityText {
  playing(name: string): string;
  listening(name: string): string;
  using(name: string): string;
}

export function parsePresenceActivity(value: unknown, field: string): PresenceActivity {
  const activity = record(value, field);
  exactKeys(activity, ["kind", "name", "startedAtMs"], field);
  assertClosedValue(activity.kind, PRESENCE_ACTIVITY_KINDS, `${field} kind`);
  assertNonEmptyString(activity.name, `${field} name`);
  if (activity.name.length > 96) {
    throw new BridgeValidationError(`${field} name is too long`);
  }
  if (activity.startedAtMs !== null) assertSafeCount(activity.startedAtMs, `${field} startedAtMs`);
  return { kind: activity.kind, name: activity.name, startedAtMs: activity.startedAtMs };
}

/** The formatted activity a presence row may show, or null when it shares none. */
export function sharedActivityLabel(
  presence: {
    state: "online" | "offline" | "unknown";
    hidden: boolean;
    activity?: PresenceActivity | null;
  } | null | undefined,
  text: ActivityText,
): string | null {
  if (presence == null || presence.state !== "online" || presence.hidden || presence.activity == null) {
    return null;
  }
  return activityText(presence.activity, text);
}

/** "Playing Counter-Strike 2", "Listening to Song", "In Visual Studio Code". */
export function activityText(activity: PresenceActivity, text: ActivityText): string {
  switch (activity.kind) {
    case "playing":
      return text.playing(activity.name);
    case "listening":
      return text.listening(activity.name);
    case "using":
      return text.using(activity.name);
  }
}
