import { BridgeValidationError } from "./commandErrors";
// DM voice calls (`docs/design/dm-calls.md`). Mirrors the nine `dm_call_*` Tauri commands
// registered from `src-tauri/src/dm_call_commands.rs`, whose state methods live in
// `src-tauri/src/state/dm_calls.rs`, and the four events that module sends.
//
// A call rings every device of a friend; the first device to accept wins, the others stop as
// `answered_elsewhere`. A ring lasts 30 s; an offline friend is `unavailable` when it ends. This device
// holds one call at a time, a voice channel's or a DM call's: starting or accepting a call in a
// voice channel, or joining a voice channel in a call (`scoped_voice_join`), is refused
// `already_in_call`, and the UI offers to leave the other call first. Starting and accepting open
// the devices the voice settings select; devices that do not open leave the call without audio,
// the reason in `mediaError`, while the backend tries them again. A lost device or a changed
// system default never ends the call; `deviceState` says how its devices stand, as in a voice
// channel. Push-to-talk, device selection and how loud the friend plays (their voice volume) are
// the voice channels' own (`scopedVoiceBridge.ts`).
//
// Events carry state: `dm-call-incoming` when a ring starts here, `dm-call-changed` with the
// whole state at every change, `dm-call-ended` with a transient owner/entry/reason envelope,
// `dm-call-speaking` with who speaks in the call (at most ten a second, as a voice channel's).
// Its nested log entry and the persisted call log keep their existing shape.
// A malformed event payload is dropped, never handed on.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { type AudioDeviceState, parseAudioDeviceState } from "./scopedVoiceBridge";
import { assertNativeCounter, matchesSessionIdentity } from "./sessionBinding";

import {
  array,
  assertBoolean,
  assertClosedValue,
  assertScopedId,
  assertSafeCount,
  exactKeys,
  record,
  U32_MAX,
} from "./scopedValidation";

export const DM_CALL_INCOMING_EVENT = "dm-call-incoming";
export const DM_CALL_CHANGED_EVENT = "dm-call-changed";
export const DM_CALL_ENDED_EVENT = "dm-call-ended";
export const DM_CALL_SPEAKING_EVENT = "dm-call-speaking";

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
  "dm_call_state_changed",
  "dm_call_declined_try_later",
] as const;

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
  "declined_try_later",
  "busy",
  "unavailable",
  "cancelled",
  "answered_elsewhere",
  "failed",
] as const;

/**
 * How a call ended, as this device saw it: `completed` (media ran), `missed` (incoming, not
 * answered here), `no_answer` (outgoing, nobody answered in 30 s), `declined`,
 * `declined_try_later` (outgoing: the friend declined or missed recent calls and this one was
 * refused before it rang; `dm_call_declined_try_later` refuses a start while that lasts), `busy`
 * (outgoing: every reachable device was in a call; incoming: this device was), `unavailable`
 * (outgoing: no device could be reached), `cancelled` (hung up before an answer),
 * `answered_elsewhere` (another device of this account answered or declined it) or `failed`.
 */
export type DmCallOutcome = (typeof DM_CALL_OUTCOMES)[number];

/** Why the devices are not open on the call's media. */
export const DM_CALL_MEDIA_ERRORS = [
  "unsupported",
  "device_unavailable",
  "permission_denied",
  "device_busy",
  "unsupported_format",
  "audio_failed",
] as const;

export type DmCallMediaError = (typeof DM_CALL_MEDIA_ERRORS)[number];

export interface DmCall {
  /** Whether the authenticated invite requested video. */
  video: boolean;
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
  owner: DmCallOwner | null;
  /** This device's current call, `null` when idle. */
  call: DmCall | null;
  /** Incoming accept acknowledged a surface that displayed video. */
  cameraOnAccept: boolean;
  /** A native answer still waits for this webview's OS permission step (#187). */
  permissionPending: boolean;
  /** This webview refused the microphone: the connected call stays muted without devices. */
  permissionDenied: boolean;
  /** Whether the devices are open on the call's media. */
  mediaActive: boolean;
  mediaError: DmCallMediaError | null;
  /** How the call media's devices stand; `null` without media. */
  deviceState: AudioDeviceState | null;
  muted: boolean;
  deafened: boolean;
}

/** One call of this device's call log. */
export interface DmCallLogEntry {
  /** Whether the authenticated invite requested video. */
  video: boolean;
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
  /** Whether the authenticated invite requested video. */
  video: boolean;
  owner: DmCallOwner;
  callId: string;
  peerAccountId: string;
  ringingSinceMs: number;
}

export interface DmCallOwner {
  accountId: string;
  localDeviceId: string;
  localDeviceGeneration: number;
  callSession: string;
}
/** `peer_needs_update`: no device of the callee could be rung, and one runs a build without calls. */
export const DM_CALL_END_REASONS = ["blocked_locally", "contact_ended", "authority_changed", "peer_needs_update"] as const;
export type DmCallEndReason = (typeof DM_CALL_END_REASONS)[number];
export interface DmCallEnded { owner: DmCallOwner; entry: DmCallLogEntry; reason: DmCallEndReason | null }
export interface DmCallInitiation { owner: DmCallOwner; callId: string }
export interface DmCallStartResponse { state: DmCallState; initiation: DmCallInitiation }
/**
 * Who speaks in this device's call, this device's account included: `callId` `null` and nobody
 * speaking outside a call.
 */
export interface DmCallSpeakers {
  callId: string | null;
  speakers: { accountId: string }[];
}
export const dmCallOwnerKey = (owner: DmCallOwner) =>
  `${owner.accountId}:${owner.localDeviceId}:${owner.localDeviceGeneration}:${owner.callSession}`;

function parseDmCallOwner(value: unknown): DmCallOwner {
  const owner = record(value, "DM call owner");
  exactKeys(owner, ["accountId", "localDeviceId", "localDeviceGeneration", "callSession"], "DM call owner");
  assertScopedId(owner.accountId, "DM owner account"); assertScopedId(owner.localDeviceId, "DM owner device");
  assertSafeCount(owner.localDeviceGeneration, "DM owner generation", U32_MAX);
  if (owner.localDeviceGeneration === 0) throw new BridgeValidationError("DM owner generation is zero");
  assertNativeCounter(owner.callSession, "DM call session", true);
  return { accountId: owner.accountId, localDeviceId: owner.localDeviceId,
    localDeviceGeneration: owner.localDeviceGeneration, callSession: owner.callSession };
}
function parseDmCallEnded(value: unknown): DmCallEnded {
  const event = record(value, "DM call ended");
  exactKeys(event, ["owner", "entry", "reason"], "DM call ended");
  if (event.reason !== null) assertClosedValue(event.reason, DM_CALL_END_REASONS, "DM call end reason");
  return { owner: parseDmCallOwner(event.owner), entry: parseDmCallLogEntry(event.entry), reason: event.reason };
}

const CALL_ID_PATTERN = /^[0-9a-f]{32}$/u;

function assertCallId(value: unknown, field: string): asserts value is string {
  if (typeof value !== "string" || !CALL_ID_PATTERN.test(value)) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
}

function assertOptionalCount(value: unknown, field: string): asserts value is number | null {
  if (value !== null) assertSafeCount(value, field);
}

function parseDmCall(value: unknown): DmCall {
  const call = record(value, "DM call");
  assertBoolean(call.video, "DM call video");
  exactKeys(
    call,
    [
      "callId",
      "peerAccountId",
      "video",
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
    throw new BridgeValidationError("DM call connectedAtMs is invalid");
  }
  return {
    video: call.video,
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
  exactKeys(
    state,
    ["owner", "call", "cameraOnAccept", "permissionPending", "permissionDenied", "mediaActive",
      "mediaError", "deviceState", "muted", "deafened"],
    "DM call state",
  );
  const call = state.call === null ? null : parseDmCall(state.call);
  const owner = state.owner === null ? null : parseDmCallOwner(state.owner);
  if (call !== null && owner === null) throw new BridgeValidationError("DM call owner is missing");
  assertBoolean(state.cameraOnAccept, "DM call cameraOnAccept");
  assertBoolean(state.permissionPending, "DM call state permissionPending");
  assertBoolean(state.permissionDenied, "DM call state permissionDenied");
  if (state.permissionPending && state.permissionDenied) {
    throw new BridgeValidationError("DM call state cannot both wait for and refuse the permission");
  }
  assertBoolean(state.mediaActive, "DM call state mediaActive");
  let mediaError: DmCallMediaError | null = null;
  if (state.mediaError !== null) {
    assertClosedValue(state.mediaError, DM_CALL_MEDIA_ERRORS, "DM call state mediaError");
    mediaError = state.mediaError;
  }
  const deviceState = parseAudioDeviceState(state.deviceState, "DM call state deviceState");
  assertBoolean(state.muted, "DM call state muted");
  assertBoolean(state.deafened, "DM call state deafened");
  return {
    owner,
    call,
    cameraOnAccept: state.cameraOnAccept,
    permissionPending: state.permissionPending,
    permissionDenied: state.permissionDenied,
    mediaActive: state.mediaActive,
    mediaError,
    deviceState,
    muted: state.muted,
    deafened: state.deafened,
  };
}
function parseOwnedDmCallState(value: unknown, owner: DmCallOwner): DmCallState {
  const state = parseDmCallState(value);
  if (state.owner !== null && !matchesSessionIdentity(state.owner, owner)) throw new BridgeValidationError("DM call response owner changed");
  return state;
}

function parseDmCallLogEntry(value: unknown): DmCallLogEntry {
  const entry = record(value, "DM call log entry");
  assertBoolean(entry.video, "DM call video");
  exactKeys(
    entry,
    [
      "callId",
      "peerAccountId",
      "video",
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
    video: entry.video,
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

function parseDmCallSpeakers(value: unknown): DmCallSpeakers {
  const response = record(value, "DM call speakers");
  exactKeys(response, ["callId", "speakers"], "DM call speakers");
  if (response.callId !== null) assertCallId(response.callId, "DM call speakers callId");
  const speakers = array(response.speakers, "DM call speakers speakers").map((value) => {
    const speaker = record(value, "DM call speaker");
    exactKeys(speaker, ["accountId"], "DM call speaker");
    assertScopedId(speaker.accountId, "DM call speaker accountId");
    return { accountId: speaker.accountId };
  });
  if (response.callId === null && speakers.length > 0) {
    throw new BridgeValidationError("DM call speakers outside a call are invalid");
  }
  if (speakers.length > 2) throw new BridgeValidationError("DM call speakers are invalid");
  return { callId: response.callId, speakers };
}

function parseDmCallIncoming(value: unknown): DmCallIncoming {
  const ring = record(value, "DM call incoming");
  assertBoolean(ring.video, "DM call video");
  exactKeys(ring, ["owner", "callId", "peerAccountId", "ringingSinceMs", "video"],
    "DM call incoming");
  assertCallId(ring.callId, "callId");
  assertScopedId(ring.peerAccountId, "peerAccountId");
  assertSafeCount(ring.ringingSinceMs, "DM call incoming ringingSinceMs");
  return {
    video: ring.video,
    owner: parseDmCallOwner(ring.owner),
    callId: ring.callId,
    peerAccountId: ring.peerAccountId,
    ringingSinceMs: ring.ringingSinceMs,
  };
}

/** Calls a friend, ringing every device of theirs. */
export async function dmCallStart(peerAccountId: string, owner: DmCallOwner,
  video: boolean): Promise<DmCallStartResponse> {
  assertScopedId(peerAccountId, "peerAccountId");
  parseDmCallOwner(owner);
  assertBoolean(video, "video");
  const response = record(await invoke<unknown>("dm_call_start", { peerAccountId, owner, video }),
    "DM call start");
  exactKeys(response, ["state", "initiation"], "DM call start");
  const initiation = record(response.initiation, "DM call initiation");
  exactKeys(initiation, ["owner", "callId"], "DM call initiation");
  const source = parseDmCallOwner(initiation.owner);
  assertCallId(initiation.callId, "Initiated call id");
  if (dmCallOwnerKey(source) !== dmCallOwnerKey(owner)) throw new BridgeValidationError("DM initiation owner changed");
  return { state: parseOwnedDmCallState(response.state, owner), initiation: { owner: source, callId: initiation.callId } };
}

/** Accepts the call that rings here. */
export async function dmCallAccept(callId: string, owner: DmCallOwner,
  video: boolean): Promise<DmCallState> {
  assertCallId(callId, "callId");
  parseDmCallOwner(owner);
  assertBoolean(video, "video");
  return invoke<unknown>("dm_call_accept", { callId, owner,
    video }).then((state) => parseOwnedDmCallState(state, owner));
}

/**
 * Answers the OS permission step after a lock-screen or CallKit answer (#187): a granted
 * microphone opens the call's devices, `camera` arms a granted video answer, and a refusal keeps
 * the connected call muted with its notice.
 */
export async function dmCallAcceptPermission(callId: string, owner: DmCallOwner,
  granted: boolean, camera: boolean): Promise<DmCallState> {
  assertCallId(callId, "callId");
  parseDmCallOwner(owner);
  assertBoolean(granted, "granted");
  assertBoolean(camera, "camera");
  return invoke<unknown>("dm_call_accept_permission", { callId, owner, granted,
    camera }).then((state) => parseOwnedDmCallState(state, owner));
}

/**
 * Declines the call that rings here: the caller hears it declined, and this account's other
 * devices stop ringing.
 */
export async function dmCallDecline(callId: string, owner: DmCallOwner): Promise<DmCallState> {
  assertCallId(callId, "callId");
  parseDmCallOwner(owner);
  return invoke<unknown>("dm_call_decline", { callId, owner }).then((state) => parseOwnedDmCallState(state, owner));
}

/** Hangs up the current call, whatever its phase: a ring here is declined. */
export async function dmCallHangUp(callId: string, owner: DmCallOwner): Promise<DmCallState> {
  assertCallId(callId, "callId"); parseDmCallOwner(owner);
  return invoke<unknown>("dm_call_hang_up", { callId, owner }).then((state) => parseOwnedDmCallState(state, owner));
}

/** Mutes and deafens the current call's media. */
export async function dmCallSetFlags(callId: string, muted: boolean, deafened: boolean, owner: DmCallOwner): Promise<DmCallState> {
  assertCallId(callId, "callId"); parseDmCallOwner(owner);
  assertBoolean(muted, "muted");
  assertBoolean(deafened, "deafened");
  return invoke<unknown>("dm_call_set_flags", { callId, muted, deafened, owner }).then((state) => parseOwnedDmCallState(state, owner));
}

export async function dmCallState(): Promise<DmCallState> {
  return invoke<unknown>("dm_call_state").then(parseDmCallState);
}

/** This device's calls with one friend, oldest first, for the DM timeline. */
export async function dmCallLog(peerAccountId: string): Promise<DmCallLog> {
  assertScopedId(peerAccountId, "peerAccountId");
  return invoke<unknown>("dm_call_log", { peerAccountId }).then(parseDmCallLog);
}

/** Who speaks in the current call now. */
export async function dmCallSpeakers(): Promise<DmCallSpeakers> {
  return invoke<unknown>("dm_call_speakers").then(parseDmCallSpeakers);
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
  onEnded: (entry: DmCallEnded) => void,
): Promise<UnlistenFn> {
  return listenParsed(DM_CALL_ENDED_EVENT, parseDmCallEnded, onEnded);
}

/** Hands on every well-formed speaking set of the call. */
export function listenForDmCallSpeaking(
  onSpeaking: (speakers: DmCallSpeakers) => void,
): Promise<UnlistenFn> {
  return listenParsed(DM_CALL_SPEAKING_EVENT, parseDmCallSpeakers, onSpeaking);
}
