import { BridgeValidationError } from "./commandErrors";
// Scoped-protocol bridge: the Space's word filter and its review queue (test
// round 1, T34). Mirrors the five `scoped_*` Tauri commands registered from
// `src-tauri/src/scoped_word_filter_commands.rs` whose own state methods live
// in `src-tauri/src/state/scoped_word_filter.rs`: `scoped_word_filter`,
// `scoped_set_word_filter`, `scoped_held_messages`, `scoped_approve_message`
// and `scoped_check_outgoing_text`.
//
// The filter is a signed Space rule every member's device enforces the same
// way: an entry matches a whole word, or a word's start (`prefix`, shown
// `salak*`), after case, diacritics, leetspeak, look-alike letters, zero-width
// characters and repeated letters are folded, and it masks the match as
// `***` everywhere (`mask`), holds the message for review (`hold`) -- hidden
// from everyone but its author and members who hold `moderate_messages` --
// or holds it and has this client refuse to send it (`block`). A hold covers
// what is written after the rule; a mask every message. A held message nobody
// approves is gone for everyone after `holdDays`. A modified client can still
// read held content on its own device: every member holds the channel's keys.
//
// Refusals are the closed `ScopedErrorCode`s: `scoped_invalid_input` for a
// malformed rule (checked here first too), `scoped_rejected` without
// `moderate_messages`, `scoped_not_found` for an approval of a revision that
// waits no more (edited, deleted, approved or gone meanwhile), and
// `scoped_word_filter_blocked` for any send the filter blocks -- the
// composer calls `scopedCheckOutgoingText` first to name the entries.
//
// Every response is flat and carries no room revision -- the scoped
// protocol has none, see `state/scoped_spaces.rs`'s own doc.

import { invoke } from "@tauri-apps/api/core";

import {
  SCOPED_AUTOMOD_REASONS,
  type ScopedAutoModReason,
} from "./scopedAutoModBridge";
import { parseScopedMessage, type ScopedMessage } from "./scopedMessageDto";
import {
  array,
  assertBoolean,
  assertClosedValue,
  assertNonEmptyString,
  assertSafeCount,
  assertScopedId,
  exactKeys,
  parseScopedOperationResponse,
  record,
  type ScopedOperationResponse,
} from "./scopedValidation";

/** How an entry matches: a whole word, or a word's start (shown `salak*`). */
export const SCOPED_WORD_FILTER_MATCHES = ["word", "prefix"] as const;

export type ScopedWordFilterMatch = (typeof SCOPED_WORD_FILTER_MATCHES)[number];

/** What a match does (see this module's own doc). */
export const SCOPED_WORD_FILTER_ACTIONS = ["mask", "hold", "block"] as const;

export type ScopedWordFilterAction = (typeof SCOPED_WORD_FILTER_ACTIONS)[number];

/** The built-in lists a Space may switch on (`crates/hub-app/data/profanity/`). */
export const SCOPED_WORD_FILTER_LISTS = ["english", "turkish"] as const;

export type ScopedWordFilterList = (typeof SCOPED_WORD_FILTER_LISTS)[number];

/** `ROOM_WORD_FILTER_PAGES * ROOM_WORD_FILTER_PAGE_ENTRIES` (`crates/hub-core/src/limits.rs`). */
export const SCOPED_WORD_FILTER_MAX_ENTRIES = 1_000;

/** `ROOM_WORD_FILTER_ENTRY_BYTES`: an entry's text bound, in UTF-8 bytes. */
export const SCOPED_WORD_FILTER_ENTRY_BYTES = 64;

/** `ROOM_WORD_FILTER_MAX_HOLD_DAYS`: the longest a held message waits. */
export const SCOPED_WORD_FILTER_MAX_HOLD_DAYS = 90;

/** `SCOPED_WORD_FILTER_DEFAULT_HOLD_DAYS`: a Space's hold days before any setting. */
export const SCOPED_WORD_FILTER_DEFAULT_HOLD_DAYS = 7;

export interface ScopedWordFilterEntry {
  text: string;
  matchMode: ScopedWordFilterMatch;
  action: ScopedWordFilterAction;
}

export interface ScopedWordFilterPreset {
  list: ScopedWordFilterList;
  action: ScopedWordFilterAction;
}

/** What `scopedSetWordFilter` makes the Space's filter: the whole of it. */
export interface ScopedWordFilterRule {
  entries: ScopedWordFilterEntry[];
  presets: ScopedWordFilterPreset[];
  holdDays: number;
}

/** The Space's filter, and whether the local account holds `moderate_messages`: changing it and reviewing need it. */
export interface ScopedWordFilter extends ScopedWordFilterRule {
  canModerate: boolean;
}

/** One message that waits for review, in its channel; `message.review` is set. */
export interface ScopedHeldMessage {
  channelId: string;
  message: ScopedMessage;
}

/** What the filter makes of a text about to be sent now, by entry label and AutoMod reason: what refuses it, and what would hold it. */
export interface ScopedOutgoingTextCheck {
  blocked: string[];
  held: string[];
  blockedReasons: ScopedAutoModReason[];
  heldReasons: ScopedAutoModReason[];
}

/** The ids a filter write authored, one per part that changed: empty when nothing did. */
export interface ScopedWordFilterWrite {
  operationIds: string[];
}

export type { ScopedOperationResponse };

const UTF8 = new TextEncoder();

/**
 * Whether `text` is an entry's text the protocol admits
 * (`RoomWordFilterEntry::validate_shape` in
 * `crates/hub-core/src/room_scoped_control.rs`): at most 64 UTF-8 bytes, free
 * of surrounding whitespace, control characters and `*`, and holding a
 * letter or a digit.
 */
export function isScopedWordFilterEntryText(text: string): boolean {
  return (
    UTF8.encode(text).length <= SCOPED_WORD_FILTER_ENTRY_BYTES &&
    text.trim() === text &&
    !/[\p{Cc}*]/u.test(text) &&
    /[\p{Alphabetic}\p{N}]/u.test(text)
  );
}

function parseEntry(value: unknown): ScopedWordFilterEntry {
  const entry = record(value, "Scoped word filter entry");
  exactKeys(entry, ["text", "matchMode", "action"], "Scoped word filter entry");
  assertNonEmptyString(entry.text, "Scoped word filter entry text");
  assertClosedValue(
    entry.matchMode,
    SCOPED_WORD_FILTER_MATCHES,
    "Scoped word filter entry matchMode",
  );
  assertClosedValue(entry.action, SCOPED_WORD_FILTER_ACTIONS, "Scoped word filter entry action");
  return { text: entry.text, matchMode: entry.matchMode, action: entry.action };
}

function parsePreset(value: unknown): ScopedWordFilterPreset {
  const preset = record(value, "Scoped word filter preset");
  exactKeys(preset, ["list", "action"], "Scoped word filter preset");
  assertClosedValue(preset.list, SCOPED_WORD_FILTER_LISTS, "Scoped word filter preset list");
  assertClosedValue(preset.action, SCOPED_WORD_FILTER_ACTIONS, "Scoped word filter preset action");
  return { list: preset.list, action: preset.action };
}

function parseScopedWordFilter(value: unknown): ScopedWordFilter {
  const response = record(value, "Scoped word filter response");
  exactKeys(
    response,
    ["entries", "presets", "holdDays", "canModerate"],
    "Scoped word filter response",
  );
  const entries = array(response.entries, "Scoped word filter entries").map(parseEntry);
  const presets = array(response.presets, "Scoped word filter presets").map(parsePreset);
  assertSafeCount(
    response.holdDays,
    "Scoped word filter holdDays",
    SCOPED_WORD_FILTER_MAX_HOLD_DAYS,
  );
  assertBoolean(response.canModerate, "Scoped word filter canModerate");
  if (entries.length > SCOPED_WORD_FILTER_MAX_ENTRIES || response.holdDays === 0) {
    throw new BridgeValidationError("Scoped word filter response is invalid");
  }
  return { entries, presets, holdDays: response.holdDays, canModerate: response.canModerate };
}

function parseScopedWordFilterWrite(value: unknown): ScopedWordFilterWrite {
  const response = record(value, "Scoped word filter write");
  exactKeys(response, ["operationIds"], "Scoped word filter write");
  const operationIds = array(response.operationIds, "Scoped word filter write operationIds").map(
    (operationId) => {
      assertScopedId(operationId, "operationId");
      return operationId;
    },
  );
  return { operationIds };
}

function parseScopedHeldMessages(value: unknown): ScopedHeldMessage[] {
  const response = record(value, "Scoped held messages response");
  exactKeys(response, ["messages"], "Scoped held messages response");
  return array(response.messages, "Scoped held messages").map((item) => {
    const held = record(item, "Scoped held message");
    exactKeys(held, ["channelId", "message"], "Scoped held message");
    assertScopedId(held.channelId, "channelId");
    const message = parseScopedMessage(held.message);
    if (message.review == null) {
      throw new BridgeValidationError("Scoped held message is invalid");
    }
    return { channelId: held.channelId, message };
  });
}

function parseLabels(value: unknown, field: string): string[] {
  return array(value, field).map((label) => {
    assertNonEmptyString(label, field);
    return label;
  });
}

function parseReasons(value: unknown, field: string): ScopedAutoModReason[] {
  return array(value, field).map((reason) => {
    assertClosedValue(reason, SCOPED_AUTOMOD_REASONS, field);
    return reason;
  });
}

function parseScopedOutgoingTextCheck(value: unknown): ScopedOutgoingTextCheck {
  const response = record(value, "Scoped outgoing text check");
  exactKeys(
    response,
    ["blocked", "held", "blockedReasons", "heldReasons"],
    "Scoped outgoing text check",
  );
  return {
    blocked: parseLabels(response.blocked, "Scoped outgoing text check blocked"),
    held: parseLabels(response.held, "Scoped outgoing text check held"),
    blockedReasons: parseReasons(
      response.blockedReasons,
      "Scoped outgoing text check blockedReasons",
    ),
    heldReasons: parseReasons(
      response.heldReasons,
      "Scoped outgoing text check heldReasons",
    ),
  };
}

/** Checks `rule` as the backend will, before invoking (see this module's own doc). */
function assertScopedWordFilterRule(rule: ScopedWordFilterRule): void {
  if (rule.entries.length > SCOPED_WORD_FILTER_MAX_ENTRIES) {
    throw new BridgeValidationError("entries is invalid");
  }
  for (const entry of rule.entries) {
    if (!isScopedWordFilterEntryText(entry.text)) throw new BridgeValidationError("entry text is invalid");
    assertClosedValue(entry.matchMode, SCOPED_WORD_FILTER_MATCHES, "entry matchMode");
    assertClosedValue(entry.action, SCOPED_WORD_FILTER_ACTIONS, "entry action");
  }
  const lists = new Set<string>();
  for (const preset of rule.presets) {
    assertClosedValue(preset.list, SCOPED_WORD_FILTER_LISTS, "preset list");
    assertClosedValue(preset.action, SCOPED_WORD_FILTER_ACTIONS, "preset action");
    if (lists.has(preset.list)) throw new BridgeValidationError("presets is invalid");
    lists.add(preset.list);
  }
  if (
    !Number.isInteger(rule.holdDays) ||
    rule.holdDays < 1 ||
    rule.holdDays > SCOPED_WORD_FILTER_MAX_HOLD_DAYS
  ) {
    throw new BridgeValidationError("holdDays is invalid");
  }
}

/** The Space's word filter; needs membership. */
export async function scopedWordFilter(spaceId: string): Promise<ScopedWordFilter> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_word_filter", { spaceId }).then(parseScopedWordFilter);
}

/** Makes `rule` the Space's word filter, writing only what changes; needs `moderate_messages`. */
export async function scopedSetWordFilter(
  spaceId: string,
  rule: ScopedWordFilterRule,
): Promise<ScopedWordFilterWrite> {
  assertScopedId(spaceId, "spaceId");
  assertScopedWordFilterRule(rule);
  return invoke<unknown>("scoped_set_word_filter", {
    spaceId,
    entries: rule.entries.map(({ text, matchMode, action }) => ({ text, matchMode, action })),
    presets: rule.presets.map(({ list, action }) => ({ list, action })),
    holdDays: rule.holdDays,
  }).then(parseScopedWordFilterWrite);
}

/** The Space's messages that wait for review, newest first; needs `moderate_messages`. */
export async function scopedHeldMessages(spaceId: string): Promise<ScopedHeldMessage[]> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_held_messages", { spaceId }).then(parseScopedHeldMessages);
}

/**
 * Approves the held revision `revisionOperationId` (its `review`'s) of the
 * message `createOperationId` creates in `channelId`; needs
 * `moderate_messages`. `scoped_not_found` once it waits no more.
 */
export async function scopedApproveMessage(
  spaceId: string,
  channelId: string,
  createOperationId: string,
  revisionOperationId: string,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedId(createOperationId, "createOperationId");
  assertScopedId(revisionOperationId, "revisionOperationId");
  return invoke<unknown>("scoped_approve_message", {
    spaceId,
    channelId,
    createOperationId,
    revisionOperationId,
  }).then(parseScopedOperationResponse);
}

/**
 * What the Space's word filter makes of `text` if it were sent now: the composer's check before
 * sending. `references` are the ones the send will carry; the people and roles they name count
 * toward AutoMod's mention limit.
 */
export async function scopedCheckOutgoingText(
  spaceId: string,
  text: string,
  references: readonly import("../state/sendIntents").SpaceReference[] = [],
): Promise<ScopedOutgoingTextCheck> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_check_outgoing_text", {
    spaceId,
    text,
    ...(references.length === 0 ? {} : { references: [...references] }),
  }).then(parseScopedOutgoingTextCheck);
}
