// Scoped-protocol bridge: voice channels (plan slice V8). Mirrors the ten
// `scoped_voice_*` Tauri commands registered from
// `src-tauri/src/scoped_voice_commands.rs` whose own state methods live in
// `src-tauri/src/state/scoped_voice.rs`, and the two events that module
// sends.
//
// Joining a voice channel joins its presence and attaches media there, with
// the selected devices opened on it; devices that do not open leave the
// device joined without media, the reason in `mediaError`. Mute and deafen
// go through presence, so the engine follows; push-to-talk is local and
// never a mute. Refusals are the closed `ScopedErrorCode`s:
// `scoped_invalid_input` for a malformed id, `scoped_rejected` for a channel
// without voice standing or a flag change outside a voice channel,
// `scoped_audio_unavailable` when this machine's devices cannot be listed.
//
// Events invalidate, except the speaking set: `scoped-voice-changed` names
// the query to ask again -- `scopedVoiceState` for `state`,
// `scopedVoiceParticipants` for `links` -- and `scoped-voice-speaking`
// carries who speaks now, at most ten times a second. Participants joining,
// leaving or changing flags arrive as the `spaceChannel` invalidation of
// `app-state-changed` (`stateEvents.ts`). A malformed event payload is
// dropped, never handed on.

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
  exactKeys,
  record,
} from "./scopedValidation";

export const SCOPED_VOICE_CHANGED_EVENT = "scoped-voice-changed";
export const SCOPED_VOICE_SPEAKING_EVENT = "scoped-voice-speaking";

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
  "audio_failed",
  "session_busy",
  "media_ended",
] as const;

export type ScopedVoiceMediaError = (typeof SCOPED_VOICE_MEDIA_ERRORS)[number];

export interface ScopedVoiceChannel {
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
  pushToTalk: boolean;
  /** Whether the push-to-talk gate is held open. */
  transmitHeld: boolean;
  /** The selected devices; `null` follows the system default. */
  inputDeviceId: string | null;
  outputDeviceId: string | null;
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

function parseScopedVoiceDevice(value: unknown): ScopedVoiceDevice {
  const device = record(value, "Scoped voice device");
  exactKeys(device, ["deviceId", "name", "isDefault"], "Scoped voice device");
  assertNonEmptyString(device.deviceId, "Scoped voice device deviceId");
  if (typeof device.name !== "string") throw new Error("Scoped voice device name is invalid");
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
    throw new Error(`${field} is invalid`);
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
  exactKeys(channel, ["spaceId", "channelId", "muted", "deafened"], "Scoped voice channel");
  assertScopedId(channel.spaceId, "spaceId");
  assertScopedId(channel.channelId, "channelId");
  assertBoolean(channel.muted, "Scoped voice channel muted");
  assertBoolean(channel.deafened, "Scoped voice channel deafened");
  return {
    spaceId: channel.spaceId,
    channelId: channel.channelId,
    muted: channel.muted,
    deafened: channel.deafened,
  };
}

function parseScopedVoiceState(value: unknown): ScopedVoiceState {
  const state = record(value, "Scoped voice state");
  exactKeys(
    state,
    [
      "channel",
      "mediaActive",
      "mediaError",
      "pushToTalk",
      "transmitHeld",
      "inputDeviceId",
      "outputDeviceId",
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
  assertBoolean(state.pushToTalk, "Scoped voice state pushToTalk");
  assertBoolean(state.transmitHeld, "Scoped voice state transmitHeld");
  assertOptionalDeviceId(state.inputDeviceId, "inputDeviceId");
  assertOptionalDeviceId(state.outputDeviceId, "outputDeviceId");
  return {
    channel,
    mediaActive: state.mediaActive,
    mediaError,
    pushToTalk: state.pushToTalk,
    transmitHeld: state.transmitHeld,
    inputDeviceId: state.inputDeviceId,
    outputDeviceId: state.outputDeviceId,
  };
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
      throw new Error("Scoped voice link state is invalid");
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
  assertBoolean(participant.blocked, "Scoped voice participant blocked");
  return {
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
    throw new Error("Scoped voice speakers channel is invalid");
  }
  const speakers = array(response.speakers, "Scoped voice speakers speakers").map(
    parseScopedVoiceSpeaker,
  );
  if (response.spaceId === null && speakers.length > 0) {
    throw new Error("Scoped voice speakers outside a channel are invalid");
  }
  return { spaceId: response.spaceId, channelId: response.channelId, speakers };
}

function parseScopedVoiceChangedEvent(value: unknown): ScopedVoiceChangedEvent {
  const event = record(value, "Scoped voice changed event");
  exactKeys(event, ["kind"], "Scoped voice changed event");
  assertClosedValue(event.kind, ["state", "links"] as const, "Scoped voice changed event kind");
  return event.kind === "state" ? { kind: "state" } : { kind: "links" };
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
  return invoke<unknown>("scoped_voice_join", { spaceId, channelId }).then(parseScopedVoiceState);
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
