// DM voice calls for the preview (test round 1, wave 3): how each friend answers a call, the calls
// the preview's device kept with Aiko, and the calls the DM call scenarios start in. A call id is
// 32 lowercase hex digits (`dmCallsBridge.ts`), derived from a readable label like every id here.

import { accountId, hexId, minutesAgo } from "../ids.mjs";

/** The call id `label` names. */
export function callId(label) {
  return hexId(`call:${label}`).slice(0, 32);
}

/** How long a call takes to ring on the friend's side, then to be answered, in the scripted answers. */
export const RINGING_AFTER_MS = 700;
export const ANSWER_AFTER_MS = 3_000;
export const DECLINE_AFTER_MS = 2_500;

/**
 * What each friend does when this device calls them: `answers` (the default), `declines`, `busy`,
 * `unavailable` (no device online), or `silent` (rings until the 45 seconds are over).
 */
export const FRIEND_ANSWERS = {
  aiko: "answers",
  kenji: "declines",
  elif: "busy",
  mert: "unavailable",
  sofia: "silent",
};

function entry(label, peerKey, direction, outcome, minutes, durationSeconds = 0) {
  const endedAtMs = minutesAgo(minutes);
  return {
    callId: callId(label),
    peerAccountId: accountId(peerKey),
    direction,
    video: false,
    outcome,
    startedAtMs: endedAtMs - (durationSeconds > 0 ? durationSeconds * 1000 + 6_000 : 20_000),
    connectedAtMs: durationSeconds > 0 ? endedAtMs - durationSeconds * 1000 : null,
    endedAtMs,
    durationMs: durationSeconds * 1000,
  };
}

/** The calls this device kept with Aiko, oldest first: a missed one, a long one, a declined one, an unanswered one. */
export function aikoCallLog() {
  return [
    entry("aiko-missed", "aiko", "incoming", "missed", 1495),
    entry("aiko-long", "aiko", "outgoing", "completed", 1000, 724),
    entry("aiko-declined", "aiko", "incoming", "declined", 500),
    entry("aiko-no-answer", "aiko", "outgoing", "no_answer", 60),
  ];
}

/**
 * The DM call part of a world: the call the scenario starts in (`script`), and the calls kept.
 * `null` script: idle. Only the `dm-call-*` scenarios carry any, so every other screenshot is as it was.
 */
export function dmCallWorldFor(scenario) {
  const scripts = {
    "dm-video-header": null,
    "dm-video-incoming": "incoming",
    "dm-video-missed": null,
    "dm-call-incoming": "incoming",
    "dm-call-incoming-in-voice": "incoming",
    "dm-call-ringing-out": "ringing-out",
    "dm-call-in-call": "in-call",
    "dm-call-permission-caller": null,
    "dm-call-permission-callee": "incoming",
    "dm-call-native-permission": "native-permission",
    "dm-call-native-denied": "native-permission-denied",
    "screen-share-dm": "in-call",
    "dm-call-log": null,
  };
  if (!Object.hasOwn(scripts, scenario)) return null;
  const video = scenario.startsWith("dm-video-");
  const log = video ? [{ ...entry("aiko-video-missed", "aiko", "incoming", "missed", 2),
    video: true }]
    : aikoCallLog();
  // The #187 states: the OS probe is still waiting, so the asking state is what shows.
  const permissions = scenario.startsWith("dm-call-permission-") ||
    scenario === "dm-call-native-permission"
    ? { microphone: "hold" }
    : undefined;
  return { script: scripts[scenario], peerKey: "aiko", log, video, camera: video, permissions };
}
