import { BridgeValidationError } from "./commandErrors";
// Scoped-protocol bridge: online presence and typing (plan slices S44f and
// S45c, ADR 0055 owner decisions 77 to 83). Mirrors the five Tauri commands
// registered from `src-tauri/src/scoped_commands.rs` --
// `scoped_space_presence`, `scoped_set_typing`, `scoped_channel_typers`,
// `get_presence_settings` and `set_presence_settings` -- whose state methods
// and DTOs live in `src-tauri/src/state/presence_settings.rs`, and the
// `scoped-typing-changed` event `src-tauri/src/typing_events.rs` sends.
//
// A member is online while one of its devices announced itself less than 150
// seconds ago; `lastSeenMs` is its newest signed announcement, `null` when
// it hid it or was never seen. `link` is non-null only for an online member
// this device holds a live session with. Asked for a voice channel, the
// answer holds only the people in it now (a call's screens read their links
// so, never the whole Space). Presence changes arrive as the
// `spacePresence` invalidation of `app-state-changed` (`stateEvents.ts`), at
// most once a second per Space. Both settings apply to this device only. A
// malformed event payload is dropped, never handed on.
//
// Typing: each event replaces its channel's list, kept until the channel's
// next event; the UI never ends a typer itself -- the backend ends one eight
// seconds after its last signal and sends that change. One listener serves the
// channels on screen (`scopedTypingWatch.ts`), and a channel is read with
// `scopedChannelTypers` once it stands, for a view shown after the channel's
// last event. Call `scopedSetTyping(true)` on input at most every five
// seconds, and `false` on send, blur or clear.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import {
  parsePresenceActivity,
  type PresenceActivity,
} from "../shared/presence/presenceActivity";

import {
  array,
  assertBoolean,
  assertClosedValue,
  assertSafeCount,
  assertScopedId,
  exactKeys,
  record,
  U32_MAX,
} from "./scopedValidation";

export const SCOPED_TYPING_CHANGED_EVENT = "scoped-typing-changed";

/** The most typers one channel shows (`TYPING_MAX_HELD_PER_CHANNEL` in `hub-core`). */
export const MAX_SCOPED_CHANNEL_TYPERS = 32;

export const SCOPED_PEER_LINK_PATHS = ["direct", "relayed", "unknown"] as const;

export type ScopedPeerLinkPath = (typeof SCOPED_PEER_LINK_PATHS)[number];

/** The live session this device holds with an online member, read when asked. */
export interface ScopedPeerLink {
  path: ScopedPeerLinkPath;
  rttMs: number | null;
}

export interface ScopedMemberPresence {
  accountId: string;
  online: boolean;
  /** Absent from older native/preview responses; normal non-mirror when absent. */
  mirror?: boolean;
  lastSeenMs: number | null;
  link: ScopedPeerLink | null;
  /** What the member is doing now; absent when nothing is shared. */
  activity?: PresenceActivity;
}

export interface ScopedSpacePresence {
  members: ScopedMemberPresence[];
  /** Whether this device shares its own status. */
  sharing: boolean;
}

/** This device's presence settings. */
export interface PresenceSettings {
  shareStatus: boolean;
  typingIndicators: boolean;
}

/** Who types in one channel now, the local account left out, the most recent first. */
export interface ScopedTypingChanged {
  spaceId: string;
  channelId: string;
  /** The thread (its anchor) the typers write in; absent for the channel itself. */
  thread?: string;
  accountIds: string[];
}

function parseScopedPeerLink(value: unknown, field: string): ScopedPeerLink {
  const link = record(value, field);
  exactKeys(link, ["path", "rttMs"], field);
  assertClosedValue(link.path, SCOPED_PEER_LINK_PATHS, `${field} path`);
  if (link.rttMs !== null) assertSafeCount(link.rttMs, `${field} rttMs`, U32_MAX);
  return { path: link.path, rttMs: link.rttMs };
}

function parseScopedMemberPresence(value: unknown, field: string): ScopedMemberPresence {
  const member = record(value, field);
  const hasMirror = Object.prototype.hasOwnProperty.call(member, "mirror");
  const hasActivity = Object.prototype.hasOwnProperty.call(member, "activity");
  exactKeys(
    member,
    [
      "accountId",
      "online",
      "lastSeenMs",
      "link",
      ...(hasMirror ? ["mirror"] : []),
      ...(hasActivity ? ["activity"] : []),
    ],
    field,
  );
  assertScopedId(member.accountId, `${field} accountId`);
  assertBoolean(member.online, `${field} online`);
  if (hasMirror) assertBoolean(member.mirror, `${field} mirror`);
  if (member.mirror === true && !member.online) {
    throw new BridgeValidationError(`${field} mirror is invalid`);
  }
  if (member.lastSeenMs !== null) assertSafeCount(member.lastSeenMs, `${field} lastSeenMs`);
  const link = member.link === null ? null : parseScopedPeerLink(member.link, `${field} link`);
  if (link !== null && !member.online) {
    throw new BridgeValidationError(`${field} link is invalid`);
  }
  const activity = hasActivity && member.activity !== null
    ? parsePresenceActivity(member.activity, `${field} activity`)
    : undefined;
  if (activity !== undefined && !member.online) {
    throw new BridgeValidationError(`${field} activity is invalid`);
  }
  return {
    accountId: member.accountId,
    online: member.online,
    ...(hasMirror ? { mirror: member.mirror as boolean } : {}),
    lastSeenMs: member.lastSeenMs,
    link,
    ...(activity === undefined ? {} : { activity }),
  };
}

export function parseScopedSpacePresence(value: unknown): ScopedSpacePresence {
  const context = "Scoped space presence response";
  const response = record(value, context);
  exactKeys(response, ["members", "sharing"], context);
  assertBoolean(response.sharing, `${context} sharing`);
  return {
    members: array(response.members, `${context} members`).map((member) =>
      parseScopedMemberPresence(member, `${context} member`),
    ),
    sharing: response.sharing,
  };
}

export function parsePresenceSettings(value: unknown): PresenceSettings {
  const context = "Presence settings response";
  const settings = record(value, context);
  exactKeys(settings, ["shareStatus", "typingIndicators"], context);
  assertBoolean(settings.shareStatus, `${context} shareStatus`);
  assertBoolean(settings.typingIndicators, `${context} typingIndicators`);
  return { shareStatus: settings.shareStatus, typingIndicators: settings.typingIndicators };
}

export function parseScopedTypingChanged(value: unknown): ScopedTypingChanged {
  return parseScopedChannelTypers(value, "Scoped typing event");
}

/** One channel's typers, as the typing event and `scoped_channel_typers` carry them. */
function parseScopedChannelTypers(value: unknown, context: string): ScopedTypingChanged {
  const event = record(value, context);
  exactKeys(
    event,
    ["spaceId", "channelId", ...(Object.hasOwn(event, "thread") ? ["thread"] : []), "accountIds"],
    context,
  );
  assertScopedId(event.spaceId, `${context} spaceId`);
  assertScopedId(event.channelId, `${context} channelId`);
  if (event.thread !== undefined) assertScopedId(event.thread, `${context} thread`);
  const accountIds = array(event.accountIds, `${context} accountIds`).map((accountId) => {
    assertScopedId(accountId, `${context} accountId`);
    return accountId;
  });
  if (accountIds.length > MAX_SCOPED_CHANNEL_TYPERS) {
    throw new BridgeValidationError(`${context} accountIds are invalid`);
  }
  return {
    spaceId: event.spaceId,
    channelId: event.channelId,
    ...(event.thread === undefined ? {} : { thread: event.thread as string }),
    accountIds,
  };
}

/**
 * Every member of the Space with its online presence, or with `channelId` only the people in
 * that voice channel now: a call's answer grows with the call, not the Space.
 */
export async function scopedSpacePresence(
  spaceId: string,
  channelId?: string,
): Promise<ScopedSpacePresence> {
  assertScopedId(spaceId, "spaceId");
  if (channelId !== undefined) assertScopedId(channelId, "channelId");
  const args = channelId === undefined ? { spaceId } : { spaceId, channelId };
  return invoke<unknown>("scoped_space_presence", args).then(parseScopedSpacePresence);
}

/** Who types in the channel now, for a view shown after the channel's last typing event. */
export async function scopedChannelTypers(
  spaceId: string,
  channelId: string,
  thread?: string,
): Promise<ScopedTypingChanged> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  if (thread !== undefined) assertScopedId(thread, "thread");
  const value = await invoke<unknown>("scoped_channel_typers", {
    spaceId,
    channelId,
    ...(thread === undefined ? {} : { thread }),
  });
  const typers = parseScopedChannelTypers(value, "Scoped channel typers response");
  if (typers.spaceId !== spaceId || typers.channelId !== channelId || typers.thread !== thread) {
    throw new BridgeValidationError("Scoped channel typers response names another channel");
  }
  return typers;
}

/** This device types in the channel (at most every five seconds), or stops (on send or clear). */
export async function scopedSetTyping(
  spaceId: string,
  channelId: string,
  typing: boolean,
  thread?: string,
): Promise<void> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertBoolean(typing, "typing");
  if (thread !== undefined) assertScopedId(thread, "thread");
  await invoke<unknown>("scoped_set_typing", {
    spaceId,
    channelId,
    typing,
    ...(thread === undefined ? {} : { thread }),
  });
}

export async function getPresenceSettings(): Promise<PresenceSettings> {
  return invoke<unknown>("get_presence_settings").then(parsePresenceSettings);
}

/** Persists and applies this device's presence settings. */
export async function setPresenceSettings(settings: PresenceSettings): Promise<PresenceSettings> {
  assertBoolean(settings.shareStatus, "shareStatus");
  assertBoolean(settings.typingIndicators, "typingIndicators");
  return invoke<unknown>("set_presence_settings", {
    shareStatus: settings.shareStatus,
    typingIndicators: settings.typingIndicators,
  }).then(parsePresenceSettings);
}

/** Hands on every well-formed `scoped-typing-changed` event. */
export function listenForScopedTyping(
  onChanged: (event: ScopedTypingChanged) => void,
): Promise<UnlistenFn> {
  return listen<unknown>(SCOPED_TYPING_CHANGED_EVENT, (event) => {
    let parsed: ScopedTypingChanged;
    try {
      parsed = parseScopedTypingChanged(event.payload);
    } catch {
      return;
    }
    onChanged(parsed);
  });
}
