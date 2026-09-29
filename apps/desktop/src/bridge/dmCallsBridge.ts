// DM voice calls (`docs/design/dm-calls.md`). Mirrors the seven `dm_call_*` Tauri commands
// registered from `src-tauri/src/dm_call_commands.rs`, whose state methods live in
// `src-tauri/src/state/dm_calls.rs`, and the three events that module sends.
//
// A call rings every device of a friend; the first device to accept wins, the others stop as
// `answered_elsewhere`. A ring lasts 45 s; an offline friend is `unavailable` at once. This device
// holds one call at a time, a voice channel's or a DM call's: starting or accepting a call in a
// voice channel, or joining a voice channel in a call (`scoped_voice_join`), is refused
// `already_in_call`, and the UI offers to leave the other call first. Starting and accepting open
// the devices the voice settings select; devices that do not open leave the call without audio,
// the reason in `mediaError`. Push-to-talk and device selection are the voice channels' own
// (`scopedVoiceBridge.ts`).
//
// Events carry state: `dm-call-incoming` when a ring starts here, `dm-call-changed` with the
// whole state at every change, `dm-call-ended` with the call's log entry. A malformed event
// payload is dropped, never handed on.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import {
  array,
  assertBoolean,
  assertClosedValue,
  assertScopedId,
  assertSafeCount,
  exactKeys,
  record,
} from "./scopedValidation";

export const DM_CALL_INCOMING_EVENT = "dm-call-incoming";
export const DM_CALL_CHANGED_EVENT = "dm-call-changed";
export const DM_CALL_ENDED_EVENT = "dm-call-ended";

/** How long a call rings before its caller gives up, in milliseconds. */
export const DM_CALL_RING_TIMEOUT_MS = 45_000;

/**
 * The refusals of the DM call commands beside `invalid_account_id` (a malformed peer id) and
 * `friend_network_unavailable` (no ready account).
 */
export const DM_CALL_ERROR_CODES = [
  "already_in_call",
  "dm_call_not_a_contact",
  "dm_call_network_unavailable",
  "dm_call_unknown",
  "dm_call_not_in_call",
  "dm_call_invalid_id",
  "dm_call_unavailable",
] as const;

export type DmCallErrorCode = (typeof DM_CALL_ERROR_CODES)[number];

export const DM_CALL_DIRECTIONS = ["outgoing", "incoming"] as const;
export type DmCallDirection = (typeof DM_CALL_DIRECTIONS)[number];

/** `ringing`: outgoing, the friend's devices ring; incoming, this device rings. */
export const DM_CALL_PHASES = ["ringing", "connecting", "in_call"] as const;
export type DmCallPhase = (typeof DM_CALL_PHASES)[number];

export const DM_CALL_OUTCOMES = [
  "completed",
  "missed",
  "no_answer",
  "declined",
  "busy",
  "unavailable",
  "cancelled",
  "answered_elsewhere",
  "failed",
] as const;

/**
 * How a call ended, as this device saw it: `completed` (media ran), `missed` (incoming, not
 * answered here), `no_answer` (outgoing, nobody answered in 45 s), `declined`, `busy`
 * (outgoing: every reachable device was in a call; incoming: this device was), `unavailable`
 * (outgoing: no device could be reached), `cancelled` (hung up before an answer),
 * `answered_elsewhere` (another device of this account took it) or `failed`.
 */
export type DmCallOutcome = (typeof DM_CALL_OUTCOMES)[number];

/** Why the devices are not open on the call's media. */
export const DM_CALL_MEDIA_ERRORS = [
  "unsupported",
  "device_unavailable",
  "permission_denied",
  "device_busy",
  "audio_failed",
] as const;

export type DmCallMediaError = (typeof DM_CALL_MEDIA_ERRORS)[number];

export interface DmCall {
  /** 32 lowercase hex digits, shared by every device the call rings. */
  callId: string;
  peerAccountId: string;
  direction: DmCallDirection;
  phase: DmCallPhase;
  /** When the call started ringing here, in Unix milliseconds. */
  startedAtMs: number;
  /** When its media started, in Unix milliseconds. */
  connectedAtMs: number | null;
  /** Outgoing: whether at least one device of the friend rings. */
  peerRinging: boolean;
}

export interface DmCallState {
  /** This device's current call, `null` when idle. */
  call: DmCall | null;
  /** Whether the devices are open on the call's media. */
  mediaActive: boolean;
  mediaError: DmCallMediaError | null;
  muted: boolean;
  deafened: boolean;
}

/** One call of this device's call log. */
export interface DmCallLogEntry {
  callId: string;
  peerAccountId: string;
  direction: DmCallDirection;
  outcome: DmCallOutcome;
  startedAtMs: number;
  connectedAtMs: number | null;
  endedAtMs: number;
  /** How long the call's media ran; 0 for a call that never connected. */
  durationMs: number;
}

export interface DmCallLog {
  /** The calls with one friend, oldest first. */
  entries: DmCallLogEntry[];
}

export interface DmCallIncoming {
  callId: string;
  peerAccountId: string;
  ringingSinceMs: number;
}

const CALL_ID_PATTERN = /^[0-9a-f]{32}$/u;

function assertCallId(value: unknown, field: string): asserts value is string {
  if (typeof value !== "string" || !CALL_ID_PATTERN.test(value)) {
    throw new Error(`${field} is invalid`);
  }
}

function assertOptionalCount(value: unknown, field: string): asserts value is number | null {
  if (value !== null) assertSafeCount(value, field);
}

function parseDmCall(value: unknown): DmCall {
  const call = record(value, "DM call");
  exactKeys(
    call,
    [
      "callId",
      "peerAccountId",
      "direction",
      "phase",
      "startedAtMs",
      "connectedAtMs",
      "peerRinging",
    ],
    "DM call",
  );
  assertCallId(call.callId, "callId");
  assertScopedId(call.peerAccountId, "peerAccountId");
  assertClosedValue(call.direction, DM_CALL_DIRECTIONS, "DM call direction");
  assertClosedValue(call.phase, DM_CALL_PHASES, "DM call phase");
  assertSafeCount(call.startedAtMs, "DM call startedAtMs");
  assertOptionalCount(call.connectedAtMs, "DM call connectedAtMs");
  assertBoolean(call.peerRinging, "DM call peerRinging");
  if ((call.phase === "in_call") !== (call.connectedAtMs !== null)) {
    throw new Error("DM call connectedAtMs is invalid");
  }
  return {
    callId: call.callId,
    peerAccountId: call.peerAccountId,
    direction: call.direction,
    phase: call.phase,
    startedAtMs: call.startedAtMs,
    connectedAtMs: call.connectedAtMs,
    peerRinging: call.peerRinging,
  };
}

function parseDmCallState(value: unknown): DmCallState {
  const state = record(value, "DM call state");
  exactKeys(state, ["call", "mediaActive", "mediaError", "muted", "deafened"], "DM call state");
  const call = state.call === null ? null : parseDmCall(state.call);
  assertBoolean(state.mediaActive, "DM call state mediaActive");
  let mediaError: DmCallMediaError | null = null;
  if (state.mediaError !== null) {
    assertClosedValue(state.mediaError, DM_CALL_MEDIA_ERRORS, "DM call state mediaError");
    mediaError = state.mediaError;
  }
  assertBoolean(state.muted, "DM call state muted");
  assertBoolean(state.deafened, "DM call state deafened");
  return {
    call,
    mediaActive: state.mediaActive,
    mediaError,
    muted: state.muted,
    deafened: state.deafened,
  };
}

function parseDmCallLogEntry(value: unknown): DmCallLogEntry {
  const entry = record(value, "DM call log entry");
  exactKeys(
    entry,
    [
      "callId",
      "peerAccountId",
      "direction",
      "outcome",
      "startedAtMs",
      "connectedAtMs",
      "endedAtMs",
      "durationMs",
    ],
    "DM call log entry",
  );
  assertCallId(entry.callId, "callId");
  assertScopedId(entry.peerAccountId, "peerAccountId");
  assertClosedValue(entry.direction, DM_CALL_DIRECTIONS, "DM call log entry direction");
  assertClosedValue(entry.outcome, DM_CALL_OUTCOMES, "DM call log entry outcome");
  assertSafeCount(entry.startedAtMs, "DM call log entry startedAtMs");
  assertOptionalCount(entry.connectedAtMs, "DM call log entry connectedAtMs");
  assertSafeCount(entry.endedAtMs, "DM call log entry endedAtMs");
  assertSafeCount(entry.durationMs, "DM call log entry durationMs");
  return {
    callId: entry.callId,
    peerAccountId: entry.peerAccountId,
    direction: entry.direction,
    outcome: entry.outcome,
    startedAtMs: entry.startedAtMs,
    connectedAtMs: entry.connectedAtMs,
    endedAtMs: entry.endedAtMs,
    durationMs: entry.durationMs,
  };
}

function parseDmCallLog(value: unknown): DmCallLog {
  const log = record(value, "DM call log");
  exactKeys(log, ["entries"], "DM call log");
  return { entries: array(log.entries, "DM call log entries").map(parseDmCallLogEntry) };
}

function parseDmCallIncoming(value: unknown): DmCallIncoming {
  const ring = record(value, "DM call incoming");
  exactKeys(ring, ["callId", "peerAccountId", "ringingSinceMs"], "DM call incoming");
  assertCallId(ring.callId, "callId");
  assertScopedId(ring.peerAccountId, "peerAccountId");
  assertSafeCount(ring.ringingSinceMs, "DM call incoming ringingSinceMs");
  return {
    callId: ring.callId,
    peerAccountId: ring.peerAccountId,
    ringingSinceMs: ring.ringingSinceMs,
  };
}

/** Calls a friend, ringing every device of theirs. */
export async function dmCallStart(peerAccountId: string): Promise<DmCallState> {
  assertScopedId(peerAccountId, "peerAccountId");
  return invoke<unknown>("dm_call_start", { peerAccountId }).then(parseDmCallState);
}

/** Accepts the call that rings here. */
export async function dmCallAccept(callId: string): Promise<DmCallState> {
  assertCallId(callId, "callId");
  return invoke<unknown>("dm_call_accept", { callId }).then(parseDmCallState);
}

/**
 * Declines the call that rings here: the caller hears it declined, and this account's other
 * devices stop ringing.
 */
export async function dmCallDecline(callId: string): Promise<DmCallState> {
  assertCallId(callId, "callId");
  return invoke<unknown>("dm_call_decline", { callId }).then(parseDmCallState);
}

/** Hangs up the current call, whatever its phase: a ring here is declined. */
export async function dmCallHangUp(): Promise<DmCallState> {
  return invoke<unknown>("dm_call_hang_up").then(parseDmCallState);
}

/** Mutes and deafens the current call's media. */
export async function dmCallSetFlags(muted: boolean, deafened: boolean): Promise<DmCallState> {
  assertBoolean(muted, "muted");
  assertBoolean(deafened, "deafened");
  return invoke<unknown>("dm_call_set_flags", { muted, deafened }).then(parseDmCallState);
}

export async function dmCallState(): Promise<DmCallState> {
  return invoke<unknown>("dm_call_state").then(parseDmCallState);
}

/** This device's calls with one friend, oldest first, for the DM timeline. */
export async function dmCallLog(peerAccountId: string): Promise<DmCallLog> {
  assertScopedId(peerAccountId, "peerAccountId");
  return invoke<unknown>("dm_call_log", { peerAccountId }).then(parseDmCallLog);
}

function listenParsed<T>(
  event: string,
  parse: (value: unknown) => T,
  onEvent: (payload: T) => void,
): Promise<UnlistenFn> {
  return listen<unknown>(event, (message) => {
    let parsed: T;
    try {
      parsed = parse(message.payload);
    } catch {
      return;
    }
    onEvent(parsed);
  });
}

/** Hands on every well-formed ring that starts here. */
export function listenForDmCallIncoming(
  onIncoming: (ring: DmCallIncoming) => void,
): Promise<UnlistenFn> {
  return listenParsed(DM_CALL_INCOMING_EVENT, parseDmCallIncoming, onIncoming);
}

/** Hands on the DM call state at every well-formed change. */
export function listenForDmCallChanges(
  onChanged: (state: DmCallState) => void,
): Promise<UnlistenFn> {
  return listenParsed(DM_CALL_CHANGED_EVENT, parseDmCallState, onChanged);
}

/** Hands on every well-formed log entry of a call that ended. */
export function listenForDmCallEnded(
  onEnded: (entry: DmCallLogEntry) => void,
): Promise<UnlistenFn> {
  return listenParsed(DM_CALL_ENDED_EVENT, parseDmCallLogEntry, onEnded);
}
