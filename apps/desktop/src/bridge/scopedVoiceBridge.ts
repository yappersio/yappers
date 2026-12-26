import { BridgeValidationError } from "./commandErrors";
// Scoped-protocol bridge: voice channels (plan slice V8). Mirrors the
// `scoped_voice_*` Tauri commands registered from
// `src-tauri/src/scoped_voice_commands.rs` whose own state methods live in
// `src-tauri/src/state/scoped_voice.rs`, and the four events that module
// sends.
//
// Joining a voice channel joins its presence and attaches media there, with
// the selected devices opened on it; on a desktop, devices that do not open
// leave the media running while the backend tries them again, and only where
// voice is unsupported (or on a phone) is the device left joined without
// media; the reason is in `mediaError` either way. Once media runs, the
// backend keeps its devices open: a lost device or a changed system default
// never ends the call or a screen share, and `deviceState` says how the
// devices stand -- `ready`, `fallback` (the system default stands in for a
// selected device that is missing) or `lost` (none open, why in `mediaError`;
// the call goes on silent while the backend tries again). Mute and deafen
// go through presence, so the engine follows; push-to-talk is local and
// never a mute. Refusals are the closed `ScopedErrorCode`s:
// `scoped_invalid_input` for a malformed id, `scoped_rejected` for a channel
// without voice standing or a flag change outside a voice channel,
// `scoped_audio_unavailable` when this machine's devices cannot be listed,
// and `scoped_voice_call_full`, `scoped_voice_call_full_capacity` or
// `scoped_voice_call_needs_update` when a large call has no room for this
// device (P-VOICE-FORWARDERS). How a large call stands is part of the voice
// state (`call`); `scopedVoiceTryAnotherRoute` asks for another forwarder.
//
// Events invalidate, except the speaking set: `scoped-voice-changed` names
// the query to ask again -- `scopedVoiceState` for `state`,
// `scopedVoiceParticipants` for `links` -- and `scoped-voice-speaking`
// carries who speaks now, at most ten times a second. Participants joining,
// leaving or changing flags arrive as the `spaceChannel` invalidation of
// `app-state-changed` (`stateEvents.ts`). A malformed event payload is
// dropped, never handed on.
//
// Test round 1 added three things to the voice settings. The AI noise
// suppression switch and the voice gate's sensitivity are part of the voice
// state (`aiNoiseSuppression`, `inputSensitivity`) and tune a running call at
// once. The microphone test (`scopedVoiceMicTest`) turns an input level on,
// in a call or outside one, and plays the processed microphone back on
// request: `scoped-voice-level` carries the level about twenty times a
// second and `scoped-voice-mic-test` how the test stands when that changes.
// The volume of a person on this device (`0..=200` percent of their own
// level and a local mute) is kept per account by the backend and applies to
// every voice media, the moment that person's link comes up.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import {
  array,
  assertBoolean,
  assertClosedValue,
  assertNonEmptyString,
  assertOptionalScopedId,
  assertOptionalString,
  assertSafeCount,
  assertScopedId,
  assertVoiceJoinId,
  exactKeys,
  record,
} from "./scopedValidation";

export const SCOPED_VOICE_CHANGED_EVENT = "scoped-voice-changed";
export const SCOPED_VOICE_SPEAKING_EVENT = "scoped-voice-speaking";
export const SCOPED_VOICE_LEVEL_EVENT = "scoped-voice-level";
export const SCOPED_VOICE_MIC_TEST_EVENT = "scoped-voice-mic-test";

/** The most a person can be turned up to, in percent of their own level. */
export const MAX_VOICE_PEER_GAIN_PERCENT = 200;
/** The highest sensitivity of the voice gate, in percent of the level meter's scale. */
export const MAX_VOICE_INPUT_SENSITIVITY = 100;

/** The longest audio device id the backend takes, in UTF-8 bytes. */
const MAX_AUDIO_DEVICE_ID_BYTES = 1_024;

export interface ScopedVoiceDevice {
  deviceId: string;
  name: string;
  /** The system's default device of its direction. */
  isDefault: boolean;
}

export interface ScopedVoiceDevicesResponse {
  inputs: ScopedVoiceDevice[];
  outputs: ScopedVoiceDevice[];
  /** `null` follows the system default. */
  selectedInputDeviceId: string | null;
  selectedOutputDeviceId: string | null;
}

/** Why the device is in its voice channel without media. */
export const SCOPED_VOICE_MEDIA_ERRORS = [
  "unsupported",
  "device_unavailable",
  "permission_denied",
  "device_busy",
  "unsupported_format",
  "audio_failed",
  "session_busy",
  "media_ended",
] as const;

export type ScopedVoiceMediaError = (typeof SCOPED_VOICE_MEDIA_ERRORS)[number];

/**
 * What the person should know of a large call (P-VOICE-FORWARDERS): the call left this device
 * for being full, with why, or its connection struggles, or its audio is finding another route.
 */
export const SCOPED_VOICE_CALL_NOTICES = [
  "full",
  "full_capacity",
  "needs_update",
  "struggling",
  "reconnecting",
  "links_down",
  "connection_lost",
] as const;

export type ScopedVoiceCallNotice = (typeof SCOPED_VOICE_CALL_NOTICES)[number];

/** How a large voice call stands on this device. */
export interface ScopedVoiceCall {
  /** The call runs on forwarders: past ten people. */
  forwarded: boolean;
  /** How many people this device relays the call to. */
  relayingFor: number;
  notice: ScopedVoiceCallNotice | null;
}

/**
 * How the devices a running call's media uses stand, a voice channel's or a DM call's;
 * `no_microphone`: the system default found no microphone, so the call is heard and this device
 * stays silent.
 */
export const AUDIO_DEVICE_STATES = ["ready", "fallback", "lost", "no_microphone"] as const;

export type AudioDeviceState = (typeof AUDIO_DEVICE_STATES)[number];

export interface ScopedVoiceChannel {
  joinId: string;
  video: boolean;
  canShare: boolean;
  spaceId: string;
  channelId: string;
  /** This device's own flags, as its presence carries them. */
  muted: boolean;
  deafened: boolean;
}

export interface ScopedVoiceState {
  /** The voice channel this device is in, `null` in none. */
  channel: ScopedVoiceChannel | null;
  /** Whether media runs there: devices open, linked to the other participants. */
  mediaActive: boolean;
  mediaError: ScopedVoiceMediaError | null;
  /** How the media's devices stand; `null` without media. */
  deviceState: AudioDeviceState | null;
  pushToTalk: boolean;
  /** Whether the push-to-talk gate is held open. */
  transmitHeld: boolean;
  /** The selected devices; `null` follows the system default. */
  inputDeviceId: string | null;
  outputDeviceId: string | null;
  /** Whether the AI noise suppression cleans the microphone before the rest of the chain. */
  aiNoiseSuppression: boolean;
  /** The voice gate's sensitivity: `0..=100` percent of the meter's scale, `0` letting all through. */
  inputSensitivity: number;
  /**
   * Whether the echo canceller may hear the whole system's sound; `null` where there is nothing
   * to choose (only macOS asks the person for it).
   */
  systemEcho: boolean | null;
  call: ScopedVoiceCall;
}

export interface ScopedVoiceTransmitResponse {
  /** Whether capture is sent now. */
  transmitting: boolean;
}

export const SCOPED_VOICE_LINK_PATHS = ["direct", "relayed", "unknown"] as const;
export type ScopedVoiceLinkPath = (typeof SCOPED_VOICE_LINK_PATHS)[number];

export const SCOPED_VOICE_LINK_RETRY_REASONS = ["failed", "busy"] as const;
export type ScopedVoiceLinkRetryReason = (typeof SCOPED_VOICE_LINK_RETRY_REASONS)[number];

/** How this device's voice link to one participant device stands. */
export type ScopedVoiceLink =
  | { state: "dialing" }
  | { state: "awaiting_peer" }
  | { state: "connected"; path: ScopedVoiceLinkPath; initiator: boolean }
  | { state: "retrying"; reason: ScopedVoiceLinkRetryReason };

export interface ScopedVoiceParticipant {
  video: boolean;
  accountId: string;
  /**
   * The member's display name as the Space's member list has it; `null` until this device holds
   * one.
   */
  displayName: string | null;
  deviceId: string;
  muted: boolean;
  deafened: boolean;
  /** Since when it takes part as far as this device knows, in Unix milliseconds. */
  sinceMs: number;
  isLocal: boolean;
  /** `null` for this device itself and in a channel this device has no media in. */
  link: ScopedVoiceLink | null;
  /**
   * Whether the local account blocked the participant (plan slice S40): it stays in the channel and
   * linked, but this device plays nothing of it.
   */
  blocked: boolean;
}

export interface ScopedVoiceParticipantsResponse {
  participants: ScopedVoiceParticipant[];
}

export interface ScopedVoiceSpeaker {
  accountId: string;
  deviceId: string;
}

/** Who speaks in this device's voice channel, itself included; both ids `null` and nobody speaking outside one. */
export interface ScopedVoiceSpeakers {
  spaceId: string | null;
  channelId: string | null;
  speakers: ScopedVoiceSpeaker[];
}

export type ScopedVoiceChangedEvent = { kind: "state" } | { kind: "links" };

/** Where the microphone test level comes from. */
export const SCOPED_VOICE_MIC_TEST_SOURCES = ["call", "device"] as const;
export type ScopedVoiceMicTestSource = (typeof SCOPED_VOICE_MIC_TEST_SOURCES)[number];

/** Why the microphone test's devices do not run: the `mediaError` codes its devices can meet. */
export const SCOPED_VOICE_MIC_TEST_ERRORS = [
  "unsupported",
  "device_unavailable",
  "permission_denied",
  "device_busy",
  "unsupported_format",
  "audio_failed",
] as const;
export type ScopedVoiceMicTestError = (typeof SCOPED_VOICE_MIC_TEST_ERRORS)[number];

/** How the microphone test stands. */
export interface ScopedVoiceMicTest {
  /** The test runs. */
  active: boolean;
  /** The processed microphone plays on the speaker; never in a call. */
  hearing: boolean;
  /** `call`: the level is the call's own; `device`: the test opened the devices; `null` while off. */
  source: ScopedVoiceMicTestSource | null;
  error: ScopedVoiceMicTestError | null;
}

/** The capture level since the last event, `0..=1`, and whether the voice gate let a frame by. */
export interface ScopedVoiceLevel {
  level: number;
  open: boolean;
}

/** How loud one person plays on this device. */
export interface ScopedVoicePeerVolume {
  accountId: string;
  /** `0..=200` percent of the person's own level. */
  gainPercent: number;
  /** Nothing of the person plays, whatever the gain says. */
  muted: boolean;
}

function parseScopedVoiceDevice(value: unknown): ScopedVoiceDevice {
  const device = record(value, "Scoped voice device");
  exactKeys(device, ["deviceId", "name", "isDefault"], "Scoped voice device");
  assertNonEmptyString(device.deviceId, "Scoped voice device deviceId");
  if (typeof device.name !== "string") throw new BridgeValidationError("Scoped voice device name is invalid");
  assertBoolean(device.isDefault, "Scoped voice device isDefault");
  return { deviceId: device.deviceId, name: device.name, isDefault: device.isDefault };
}

function assertOptionalDeviceId(value: unknown, field: string): asserts value is string | null {
  if (value === null) return;
  if (
    typeof value !== "string" ||
    value.length === 0 ||
    new TextEncoder().encode(value).byteLength > MAX_AUDIO_DEVICE_ID_BYTES
  ) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
}

function parseScopedVoiceDevicesResponse(value: unknown): ScopedVoiceDevicesResponse {
  const response = record(value, "Scoped voice devices response");
  exactKeys(
    response,
    ["inputs", "outputs", "selectedInputDeviceId", "selectedOutputDeviceId"],
    "Scoped voice devices response",
  );
  const inputs = array(response.inputs, "Scoped voice devices inputs").map(parseScopedVoiceDevice);
  const outputs = array(response.outputs, "Scoped voice devices outputs").map(
    parseScopedVoiceDevice,
  );
  assertOptionalDeviceId(response.selectedInputDeviceId, "selectedInputDeviceId");
  assertOptionalDeviceId(response.selectedOutputDeviceId, "selectedOutputDeviceId");
  return {
    inputs,
    outputs,
    selectedInputDeviceId: response.selectedInputDeviceId,
    selectedOutputDeviceId: response.selectedOutputDeviceId,
  };
}

function parseScopedVoiceChannel(value: unknown): ScopedVoiceChannel {
  const channel = record(value, "Scoped voice channel");
  exactKeys(channel, ["spaceId", "channelId", "muted", "deafened", "joinId", "video", "canShare"],
    "Scoped voice channel");
  assertScopedId(channel.spaceId, "spaceId");
  assertScopedId(channel.channelId, "channelId");
  assertVoiceJoinId(channel.joinId);
  assertBoolean(channel.video, "Scoped voice video");
  assertBoolean(channel.canShare, "Scoped voice stream standing");
  assertBoolean(channel.muted, "Scoped voice channel muted");
  assertBoolean(channel.deafened, "Scoped voice channel deafened");
  return {
    joinId: channel.joinId, video: channel.video, canShare: channel.canShare,
    spaceId: channel.spaceId,
    channelId: channel.channelId,
    muted: channel.muted,
    deafened: channel.deafened,
  };
}

/** A `deviceState` field of the voice or DM call state: one of the closed states, or `null`. */
export function parseAudioDeviceState(value: unknown, label: string): AudioDeviceState | null {
  if (value === null) return null;
  assertClosedValue(value, AUDIO_DEVICE_STATES, label);
  return value;
}

export function parseScopedVoiceState(value: unknown): ScopedVoiceState {
  const state = record(value, "Scoped voice state");
  exactKeys(
    state,
    [
      "channel",
      "mediaActive",
      "mediaError",
      "deviceState",
      "pushToTalk",
      "transmitHeld",
      "inputDeviceId",
      "outputDeviceId",
      "aiNoiseSuppression",
      "inputSensitivity",
      "systemEcho",
      "call",
    ],
    "Scoped voice state",
  );
  const channel = state.channel === null ? null : parseScopedVoiceChannel(state.channel);
  assertBoolean(state.mediaActive, "Scoped voice state mediaActive");
  let mediaError: ScopedVoiceMediaError | null = null;
  if (state.mediaError !== null) {
    assertClosedValue(state.mediaError, SCOPED_VOICE_MEDIA_ERRORS, "Scoped voice state mediaError");
    mediaError = state.mediaError;
  }
  const deviceState = parseAudioDeviceState(state.deviceState, "Scoped voice state deviceState");
  assertBoolean(state.pushToTalk, "Scoped voice state pushToTalk");
  assertBoolean(state.transmitHeld, "Scoped voice state transmitHeld");
  assertOptionalDeviceId(state.inputDeviceId, "inputDeviceId");
  assertOptionalDeviceId(state.outputDeviceId, "outputDeviceId");
  assertBoolean(state.aiNoiseSuppression, "Scoped voice state aiNoiseSuppression");
  assertSafeCount(
    state.inputSensitivity,
    "Scoped voice state inputSensitivity",
    MAX_VOICE_INPUT_SENSITIVITY,
  );
  const systemEcho = state.systemEcho;
  if (systemEcho !== null) assertBoolean(systemEcho, "Scoped voice state systemEcho");
  return {
    channel,
    mediaActive: state.mediaActive,
    mediaError,
    deviceState,
    pushToTalk: state.pushToTalk,
    transmitHeld: state.transmitHeld,
    inputDeviceId: state.inputDeviceId,
    outputDeviceId: state.outputDeviceId,
    aiNoiseSuppression: state.aiNoiseSuppression,
    inputSensitivity: state.inputSensitivity,
    systemEcho,
    call: parseScopedVoiceCall(state.call),
  };
}

function parseScopedVoiceCall(value: unknown): ScopedVoiceCall {
  const call = record(value, "Scoped voice call");
  exactKeys(call, ["forwarded", "relayingFor", "notice"], "Scoped voice call");
  assertBoolean(call.forwarded, "Scoped voice call forwarded");
  assertSafeCount(call.relayingFor, "Scoped voice call relayingFor");
  let notice: ScopedVoiceCallNotice | null = null;
  if (call.notice !== null) {
    assertClosedValue(call.notice, SCOPED_VOICE_CALL_NOTICES, "Scoped voice call notice");
    notice = call.notice;
  }
  return { forwarded: call.forwarded, relayingFor: call.relayingFor, notice };
}

function parseScopedVoiceTransmitResponse(value: unknown): ScopedVoiceTransmitResponse {
  const response = record(value, "Scoped voice transmit response");
  exactKeys(response, ["transmitting"], "Scoped voice transmit response");
  assertBoolean(response.transmitting, "Scoped voice transmit response transmitting");
  return { transmitting: response.transmitting };
}

function parseScopedVoiceLink(value: unknown): ScopedVoiceLink {
  const link = record(value, "Scoped voice link");
  switch (link.state) {
    case "dialing":
      exactKeys(link, ["state"], "Scoped voice link");
      return { state: "dialing" };
    case "awaiting_peer":
      exactKeys(link, ["state"], "Scoped voice link");
      return { state: "awaiting_peer" };
    case "connected":
      exactKeys(link, ["state", "path", "initiator"], "Scoped voice link");
      assertClosedValue(link.path, SCOPED_VOICE_LINK_PATHS, "Scoped voice link path");
      assertBoolean(link.initiator, "Scoped voice link initiator");
      return { state: "connected", path: link.path, initiator: link.initiator };
    case "retrying":
      exactKeys(link, ["state", "reason"], "Scoped voice link");
      assertClosedValue(link.reason, SCOPED_VOICE_LINK_RETRY_REASONS, "Scoped voice link reason");
      return { state: "retrying", reason: link.reason };
    default:
      throw new BridgeValidationError("Scoped voice link state is invalid");
  }
}

function parseScopedVoiceParticipant(value: unknown): ScopedVoiceParticipant {
  const participant = record(value, "Scoped voice participant");
  exactKeys(
    participant,
    [
      "accountId",
      "displayName",
      "deviceId",
      "muted",
      "deafened",
      "sinceMs",
      "isLocal",
      "link",
      "blocked",
      "video",
    ],
    "Scoped voice participant",
  );
  assertScopedId(participant.accountId, "accountId");
  assertOptionalString(participant.displayName, "Scoped voice participant displayName");
  assertScopedId(participant.deviceId, "deviceId");
  assertBoolean(participant.muted, "Scoped voice participant muted");
  assertBoolean(participant.deafened, "Scoped voice participant deafened");
  assertSafeCount(participant.sinceMs, "Scoped voice participant sinceMs");
  assertBoolean(participant.isLocal, "Scoped voice participant isLocal");
  const link = participant.link === null ? null : parseScopedVoiceLink(participant.link);
  assertBoolean(participant.video, "Scoped voice participant video");
  assertBoolean(participant.blocked, "Scoped voice participant blocked");
  return {
    video: participant.video,
    accountId: participant.accountId,
    displayName: participant.displayName,
    deviceId: participant.deviceId,
    muted: participant.muted,
    deafened: participant.deafened,
    sinceMs: participant.sinceMs,
    isLocal: participant.isLocal,
    link,
    blocked: participant.blocked,
  };
}

function parseScopedVoiceParticipantsResponse(value: unknown): ScopedVoiceParticipantsResponse {
  const response = record(value, "Scoped voice participants response");
  exactKeys(response, ["participants"], "Scoped voice participants response");
  const participants = array(response.participants, "Scoped voice participants").map(
    parseScopedVoiceParticipant,
  );
  return { participants };
}

function parseScopedVoiceSpeaker(value: unknown): ScopedVoiceSpeaker {
  const speaker = record(value, "Scoped voice speaker");
  exactKeys(speaker, ["accountId", "deviceId"], "Scoped voice speaker");
  assertScopedId(speaker.accountId, "accountId");
  assertScopedId(speaker.deviceId, "deviceId");
  return { accountId: speaker.accountId, deviceId: speaker.deviceId };
}

function parseScopedVoiceSpeakers(value: unknown): ScopedVoiceSpeakers {
  const response = record(value, "Scoped voice speakers");
  exactKeys(response, ["spaceId", "channelId", "speakers"], "Scoped voice speakers");
  assertOptionalScopedId(response.spaceId, "spaceId");
  assertOptionalScopedId(response.channelId, "channelId");
  if ((response.spaceId === null) !== (response.channelId === null)) {
    throw new BridgeValidationError("Scoped voice speakers channel is invalid");
  }
  const speakers = array(response.speakers, "Scoped voice speakers speakers").map(
    parseScopedVoiceSpeaker,
  );
  if (response.spaceId === null && speakers.length > 0) {
    throw new BridgeValidationError("Scoped voice speakers outside a channel are invalid");
  }
  return { spaceId: response.spaceId, channelId: response.channelId, speakers };
}

function parseScopedVoiceMicTest(value: unknown): ScopedVoiceMicTest {
  const test = record(value, "Scoped voice mic test");
  exactKeys(test, ["active", "hearing", "source", "error"], "Scoped voice mic test");
  assertBoolean(test.active, "Scoped voice mic test active");
  assertBoolean(test.hearing, "Scoped voice mic test hearing");
  let source: ScopedVoiceMicTestSource | null = null;
  if (test.source !== null) {
    assertClosedValue(test.source, SCOPED_VOICE_MIC_TEST_SOURCES, "Scoped voice mic test source");
    source = test.source;
  }
  let error: ScopedVoiceMicTestError | null = null;
  if (test.error !== null) {
    assertClosedValue(test.error, SCOPED_VOICE_MIC_TEST_ERRORS, "Scoped voice mic test error");
    error = test.error;
  }
  if (test.active !== (source !== null)) throw new BridgeValidationError("Scoped voice mic test source is invalid");
  if (test.hearing && source !== "device") {
    throw new BridgeValidationError("Scoped voice mic test hearing is invalid");
  }
  return { active: test.active, hearing: test.hearing, source, error };
}

function parseScopedVoiceLevel(value: unknown): ScopedVoiceLevel {
  const level = record(value, "Scoped voice level");
  exactKeys(level, ["level", "open"], "Scoped voice level");
  if (typeof level.level !== "number" || !(level.level >= 0 && level.level <= 1)) {
    throw new BridgeValidationError("Scoped voice level level is invalid");
  }
  assertBoolean(level.open, "Scoped voice level open");
  return { level: level.level, open: level.open };
}

function parseScopedVoicePeerVolume(value: unknown): ScopedVoicePeerVolume {
  const volume = record(value, "Scoped voice peer volume");
  exactKeys(volume, ["accountId", "gainPercent", "muted"], "Scoped voice peer volume");
  assertScopedId(volume.accountId, "accountId");
  assertSafeCount(
    volume.gainPercent,
    "Scoped voice peer volume gainPercent",
    MAX_VOICE_PEER_GAIN_PERCENT,
  );
  assertBoolean(volume.muted, "Scoped voice peer volume muted");
  return { accountId: volume.accountId, gainPercent: volume.gainPercent, muted: volume.muted };
}

function parseScopedVoicePeerVolumes(value: unknown): ScopedVoicePeerVolume[] {
  const response = record(value, "Scoped voice peer volumes");
  exactKeys(response, ["volumes"], "Scoped voice peer volumes");
  return array(response.volumes, "Scoped voice peer volumes volumes").map(
    parseScopedVoicePeerVolume,
  );
}

function parseScopedVoiceChangedEvent(value: unknown): ScopedVoiceChangedEvent {
  const event = record(value, "Scoped voice changed event");
  exactKeys(event, ["kind"], "Scoped voice changed event");
  assertClosedValue(event.kind, ["state", "links"] as const, "Scoped voice changed event kind");
  return event.kind === "state" ? { kind: "state" } : { kind: "links" };
}

/** The system added or removed an audio device: a voice channel or call missing its device
 * tries it again at once instead of on its backoff. */
export function installVoiceDeviceChangeWake(): void {
  navigator.mediaDevices?.addEventListener?.("devicechange", () => {
    void invoke("voice_devices_changed").catch(() => undefined);
  });
}

export async function scopedVoiceDevices(): Promise<ScopedVoiceDevicesResponse> {
  return invoke<unknown>("scoped_voice_devices").then(parseScopedVoiceDevicesResponse);
}

/** Selects the devices, `null` following the system default; in a voice channel they open at once. */
export async function scopedVoiceSelectDevices(
  inputDeviceId: string | null,
  outputDeviceId: string | null,
): Promise<ScopedVoiceState> {
  assertOptionalDeviceId(inputDeviceId, "inputDeviceId");
  assertOptionalDeviceId(outputDeviceId, "outputDeviceId");
  return invoke<unknown>("scoped_voice_select_devices", { inputDeviceId, outputDeviceId }).then(
    parseScopedVoiceState,
  );
}

/** Joins a voice channel, moving there from the one the device is in. */
export async function scopedVoiceJoin(
  spaceId: string,
  channelId: string,
): Promise<ScopedVoiceState> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  return invoke<unknown>("scoped_voice_join", { spaceId, channelId })
    .then(parseScopedVoiceState);
}

export async function scopedVoiceLeave(): Promise<ScopedVoiceState> {
  return invoke<unknown>("scoped_voice_leave").then(parseScopedVoiceState);
}

/** Sets this device's own mute and deafen through its presence. */
export async function scopedVoiceSetFlags(
  muted: boolean,
  deafened: boolean,
): Promise<ScopedVoiceState> {
  assertBoolean(muted, "muted");
  assertBoolean(deafened, "deafened");
  return invoke<unknown>("scoped_voice_set_flags", { muted, deafened }).then(parseScopedVoiceState);
}

export async function scopedVoiceSetPushToTalk(enabled: boolean): Promise<ScopedVoiceState> {
  assertBoolean(enabled, "enabled");
  return invoke<unknown>("scoped_voice_set_push_to_talk", { enabled }).then(
    parseScopedVoiceState,
  );
}

/** Holds the push-to-talk gate open (`true`, key down) or closes it (`false`, key up). */
export async function scopedVoiceSetTransmit(held: boolean): Promise<ScopedVoiceTransmitResponse> {
  assertBoolean(held, "held");
  return invoke<unknown>("scoped_voice_set_transmit", { held }).then(
    parseScopedVoiceTransmitResponse,
  );
}

/** Turns the AI noise suppression on or off; it tunes a running call at once and persists. */
export async function scopedVoiceSetNoiseSuppression(enabled: boolean): Promise<ScopedVoiceState> {
  assertBoolean(enabled, "enabled");
  return invoke<unknown>("scoped_voice_set_noise_suppression", { enabled }).then(
    parseScopedVoiceState,
  );
}

/** Lets the echo canceller hear the whole system's sound or not; a running call follows at once. */
export async function scopedVoiceSetSystemEcho(enabled: boolean): Promise<ScopedVoiceState> {
  assertBoolean(enabled, "enabled");
  return invoke<unknown>("scoped_voice_set_system_echo", { enabled }).then(parseScopedVoiceState);
}

/**
 * Sets the voice gate's sensitivity, `0..=100`. It applies at once; `commit`
 * keeps it across restarts, so a slider being dragged sends `false` and its
 * release `true`.
 */
export async function scopedVoiceSetInputSensitivity(
  percent: number,
  commit: boolean,
): Promise<ScopedVoiceState> {
  assertSafeCount(percent, "percent", MAX_VOICE_INPUT_SENSITIVITY);
  assertBoolean(commit, "commit");
  return invoke<unknown>("scoped_voice_set_input_sensitivity", { percent, commit }).then(
    parseScopedVoiceState,
  );
}

/**
 * Turns the microphone test on or off, and hearing oneself with it, and
 * answers how the test stands. Asking again after a failure tries the devices
 * once more. In a call the level is the call's own and hearing is off.
 */
export async function scopedVoiceMicTest(
  active: boolean,
  hearing: boolean,
): Promise<ScopedVoiceMicTest> {
  assertBoolean(active, "active");
  assertBoolean(hearing, "hearing");
  return invoke<unknown>("scoped_voice_mic_test", { active, hearing }).then(
    parseScopedVoiceMicTest,
  );
}

/** Every person whose volume on this device differs from the default. */
export async function scopedVoicePeerVolumes(): Promise<ScopedVoicePeerVolume[]> {
  return invoke<unknown>("scoped_voice_peer_volumes").then(parseScopedVoicePeerVolumes);
}

/**
 * Plays a person at `gainPercent` (`0..=200`) percent of their own level,
 * muted or not, on every voice media -- now and whenever their link comes up.
 * `commit` keeps it on this machine, so a slider being dragged sends `false`
 * and its release `true`.
 */
export async function scopedVoiceSetPeerVolume(
  accountId: string,
  gainPercent: number,
  muted: boolean,
  commit: boolean,
): Promise<ScopedVoicePeerVolume> {
  assertScopedId(accountId, "accountId");
  assertSafeCount(gainPercent, "gainPercent", MAX_VOICE_PEER_GAIN_PERCENT);
  assertBoolean(muted, "muted");
  assertBoolean(commit, "commit");
  return invoke<unknown>("scoped_voice_set_peer_volume", {
    accountId,
    gainPercent,
    muted,
    commit,
  }).then(parseScopedVoicePeerVolume);
}

export async function scopedVoiceState(): Promise<ScopedVoiceState> {
  return invoke<unknown>("scoped_voice_state").then(parseScopedVoiceState);
}

export async function scopedVoiceParticipants(
  spaceId: string,
  channelId: string,
): Promise<ScopedVoiceParticipantsResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  return invoke<unknown>("scoped_voice_participants", { spaceId, channelId }).then(
    parseScopedVoiceParticipantsResponse,
  );
}

export async function scopedVoiceSpeakers(): Promise<ScopedVoiceSpeakers> {
  return invoke<unknown>("scoped_voice_speakers").then(parseScopedVoiceSpeakers);
}

/** "Try another route" in a call on forwarders; `false` without voice media. */
export async function scopedVoiceTryAnotherRoute(): Promise<boolean> {
  const moved = await invoke<unknown>("scoped_voice_try_another_route");
  assertBoolean(moved, "Scoped voice route answer");
  return moved;
}

/** Hands on every well-formed `scoped-voice-changed` event. */
export function listenForScopedVoiceChanges(
  onChanged: (event: ScopedVoiceChangedEvent) => void,
): Promise<UnlistenFn> {
  return listen<unknown>(SCOPED_VOICE_CHANGED_EVENT, (event) => {
    let parsed: ScopedVoiceChangedEvent;
    try {
      parsed = parseScopedVoiceChangedEvent(event.payload);
    } catch {
      return;
    }
    onChanged(parsed);
  });
}

/** Hands on every well-formed speaking set. */
export function listenForScopedVoiceSpeaking(
  onSpeaking: (speakers: ScopedVoiceSpeakers) => void,
): Promise<UnlistenFn> {
  return listen<unknown>(SCOPED_VOICE_SPEAKING_EVENT, (event) => {
    let parsed: ScopedVoiceSpeakers;
    try {
      parsed = parseScopedVoiceSpeakers(event.payload);
    } catch {
      return;
    }
    onSpeaking(parsed);
  });
}

/** Hands on every well-formed input level of the microphone test. */
export function listenForScopedVoiceLevel(
  onLevel: (level: ScopedVoiceLevel) => void,
): Promise<UnlistenFn> {
  return listen<unknown>(SCOPED_VOICE_LEVEL_EVENT, (event) => {
    let parsed: ScopedVoiceLevel;
    try {
      parsed = parseScopedVoiceLevel(event.payload);
    } catch {
      return;
    }
    onLevel(parsed);
  });
}

/** Hands on every well-formed status of the microphone test. */
export function listenForScopedVoiceMicTest(
  onStatus: (status: ScopedVoiceMicTest) => void,
): Promise<UnlistenFn> {
  return listen<unknown>(SCOPED_VOICE_MIC_TEST_EVENT, (event) => {
    let parsed: ScopedVoiceMicTest;
    try {
      parsed = parseScopedVoiceMicTest(event.payload);
    } catch {
      return;
    }
    onStatus(parsed);
  });
}
