// The soundboard (design 2026-11-18 soundboard.md, sections 2 and 6): the default pack, a
// Space's own pack and its management, playing and previewing a sound in the current call,
// the local soundboard settings (master and per-person mute and volume) and the favourites.
// Every Space-scoped id is a 64-char lowercase-hex scoped id; a default sound is a small stable
// number. Every answer is checked against the exact shape the host writes; a malformed one
// throws `BridgeValidationError` and never reaches the UI.
//
// `soundboard-played` fires for every play this device hears or sends: `local` when this device
// sent it, `muted` when the local master or the sender's own mute dropped it. The UI names the
// sound from its pack, never from prose. A malformed event payload is dropped, never handed on.
//
// "My sounds" (2026-12-14): the account's own library, synced across its devices and playable
// in any call. A personal sound is named by its owner and its clip's BLAKE3 hash; its play
// carries its name (`personal`), and `pending` while this device fetches the clip.
// `soundboard-personal-clip` says how a clip asked for in a call ended: `fetched`, or
// `unreachable` when no device that holds it answered.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import { BridgeValidationError } from "./commandErrors";
import {
  array,
  assertBoolean,
  assertNonEmptyString,
  assertSafeCount,
  assertScopedId,
  exactKeys,
  record,
  U16_MAX,
} from "./scopedValidation";

export const SOUNDBOARD_PLAYED_EVENT = "soundboard-played";
export const SOUNDBOARD_PERSONAL_CLIP_EVENT = "soundboard-personal-clip";
/** `PERSONAL_SOUND_LIBRARY_MAX`: the most sounds one person's library holds. */
export const PERSONAL_SOUND_LIBRARY_MAX = 128;

/** `SPACE_SOUND_PACK_MAX`: the most sounds one Space's pack holds. */
export const SPACE_SOUND_PACK_MAX = 48;
/** `SOUND_CLIP_MIN_MS` and `SOUND_CLIP_MAX_MS`: the bounds of one clip. */
export const SOUND_CLIP_MIN_MS = 100;
export const SOUND_CLIP_MAX_MS = 8_000;
/** The longest sound name, in characters. */
export const SOUND_NAME_MAX_CHARS = 32;
/** `SOUND_CLIP_MAX_SOURCE_BYTES`: the largest file an upload may start from (32 MiB). */
export const SOUND_SOURCE_MAX_BYTES = 33_554_432;
/** The soundboard's master and per-person gain, in percent. */
export const MAX_SOUNDBOARD_GAIN_PERCENT = 200;

export type SoundRef =
  | { kind: "default"; id: number }
  | { kind: "space"; spaceId: string; soundId: string }
  | { kind: "personal"; ownerAccountId: string; clipHash: string };

/** One sound of the account's own library ("My sounds"). */
export interface PersonalSound {
  clipHash: string;
  name: string;
  emoji: string | null;
  durationMs: number;
  bytes: number;
  addedAtMs: number;
  /** This device holds the clip. */
  available: boolean;
}

/** What a personal sound's play says of it. */
export interface PersonalPlayed {
  name: string;
  emoji: string | null;
  durationMs: number;
}

/** How a personal clip asked for in a call ended. */
export interface PersonalClipEvent {
  clipHash: string;
  outcome: "fetched" | "unreachable";
}

export interface PersonalSoundUpload {
  name: string;
  emoji: string | null;
  sourceBase64: string;
  trimStartMs: number;
  trimEndMs: number;
}

export interface SpaceSound {
  soundId: string;
  name: string;
  emoji: string | null;
  durationMs: number;
  bytes: number;
  uploaderAccountId: string;
  createdAtMs: number;
  /** This device holds the clip. */
  available: boolean;
}

export interface DefaultSound {
  /** Stable, from 1. */
  id: number;
  /** The host's catalog key suffix. */
  key: string;
  emoji: string;
  /** `null` while the file is not shipped. */
  durationMs: number | null;
  /** `false` until the file ships. */
  available: boolean;
}

export interface SoundboardPeerSetting {
  muted: boolean;
  /** `0..=200`. */
  gainPercent: number;
}

export interface SoundboardSettings {
  muted: boolean;
  gainPercent: number;
  /** By account id. */
  peers: Readonly<Record<string, SoundboardPeerSetting>>;
}

export interface SoundboardAddResult {
  soundId: string;
  measuredLufs: number;
  appliedGainDb: number;
}

export interface SoundboardPlayed {
  senderAccountId: string;
  sound: SoundRef;
  /** A personal sound's name and length; `null` for a pack sound. */
  personal: PersonalPlayed | null;
  /** This device sent it. */
  local: boolean;
  /** The local master or the sender's own mute dropped it. */
  muted: boolean;
  /** A personal sound whose clip this device is fetching: it did not play yet. */
  pending: boolean;
}

export interface SpaceSoundUpload {
  spaceId: string;
  name: string;
  emoji: string | null;
  sourceBase64: string;
  trimStartMs: number;
  trimEndMs: number;
}

function assertClipDuration(value: unknown, field: string): asserts value is number {
  assertSafeCount(value, field, SOUND_CLIP_MAX_MS);
  if (value < SOUND_CLIP_MIN_MS) throw new BridgeValidationError(`${field} is invalid`);
}

function assertGainPercent(value: unknown, field: string): asserts value is number {
  assertSafeCount(value, field, MAX_SOUNDBOARD_GAIN_PERCENT);
}

function assertDefaultSoundId(value: unknown, field: string): asserts value is number {
  assertSafeCount(value, field, U16_MAX);
  if (value === 0) throw new BridgeValidationError(`${field} is invalid`);
}

function assertFiniteNumber(value: unknown, field: string): asserts value is number {
  if (typeof value !== "number" || !Number.isFinite(value)) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
}

/** A name as typed: not blank, at most `SOUND_NAME_MAX_CHARS` characters. */
function assertSoundName(value: unknown, field: string): asserts value is string {
  if (
    typeof value !== "string" ||
    value.trim().length === 0 ||
    [...value].length > SOUND_NAME_MAX_CHARS
  ) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
}

function assertOptionalEmoji(value: unknown, field: string): asserts value is string | null {
  if (value !== null) assertNonEmptyString(value, field);
}

export function parseSoundRef(value: unknown, field: string): SoundRef {
  const ref = record(value, field);
  switch (ref.kind) {
    case "default":
      exactKeys(ref, ["kind", "id"], field);
      assertDefaultSoundId(ref.id, `${field} id`);
      return { kind: "default", id: ref.id };
    case "space":
      exactKeys(ref, ["kind", "spaceId", "soundId"], field);
      assertScopedId(ref.spaceId, `${field} spaceId`);
      assertScopedId(ref.soundId, `${field} soundId`);
      return { kind: "space", spaceId: ref.spaceId, soundId: ref.soundId };
    case "personal":
      exactKeys(ref, ["kind", "ownerAccountId", "clipHash"], field);
      assertScopedId(ref.ownerAccountId, `${field} ownerAccountId`);
      assertScopedId(ref.clipHash, `${field} clipHash`);
      return { kind: "personal", ownerAccountId: ref.ownerAccountId, clipHash: ref.clipHash };
    default:
      throw new BridgeValidationError(`${field} is invalid`);
  }
}

/** `sound` as the host takes one: checked, and copied down to its kind's own keys. */
function soundRefArgument(sound: SoundRef): SoundRef {
  const copy =
    sound.kind === "default"
      ? { kind: sound.kind, id: sound.id }
      : sound.kind === "space"
        ? { kind: sound.kind, spaceId: sound.spaceId, soundId: sound.soundId }
        : { kind: sound.kind, ownerAccountId: sound.ownerAccountId, clipHash: sound.clipHash };
  return parseSoundRef(copy, "sound");
}

function parsePersonalSound(value: unknown): PersonalSound {
  const context = "Personal sound";
  const sound = record(value, context);
  exactKeys(sound, ["clipHash", "name", "emoji", "durationMs", "bytes", "addedAtMs", "available"], context);
  assertScopedId(sound.clipHash, `${context} clipHash`);
  assertNonEmptyString(sound.name, `${context} name`);
  assertOptionalEmoji(sound.emoji, `${context} emoji`);
  assertClipDuration(sound.durationMs, `${context} durationMs`);
  assertSafeCount(sound.bytes, `${context} bytes`);
  assertSafeCount(sound.addedAtMs, `${context} addedAtMs`);
  assertBoolean(sound.available, `${context} available`);
  return {
    clipHash: sound.clipHash,
    name: sound.name,
    emoji: sound.emoji,
    durationMs: sound.durationMs,
    bytes: sound.bytes,
    addedAtMs: sound.addedAtMs,
    available: sound.available,
  };
}

function parsePersonalSounds(value: unknown): PersonalSound[] {
  const sounds = array(value, "Personal sounds").map(parsePersonalSound);
  if (sounds.length > PERSONAL_SOUND_LIBRARY_MAX) throw new BridgeValidationError("Personal sounds is invalid");
  return sounds;
}

function parsePersonalPlayed(value: unknown, context: string): PersonalPlayed | null {
  if (value === null) return null;
  const personal = record(value, context);
  exactKeys(personal, ["name", "emoji", "durationMs"], context);
  assertNonEmptyString(personal.name, `${context} name`);
  assertOptionalEmoji(personal.emoji, `${context} emoji`);
  assertClipDuration(personal.durationMs, `${context} durationMs`);
  return { name: personal.name, emoji: personal.emoji, durationMs: personal.durationMs };
}

export function parsePersonalClipEvent(value: unknown): PersonalClipEvent {
  const context = "Personal clip event";
  const event = record(value, context);
  exactKeys(event, ["clipHash", "outcome"], context);
  assertScopedId(event.clipHash, `${context} clipHash`);
  if (event.outcome !== "fetched" && event.outcome !== "unreachable") {
    throw new BridgeValidationError(`${context} outcome is invalid`);
  }
  return { clipHash: event.clipHash, outcome: event.outcome };
}

function parseSpaceSound(value: unknown): SpaceSound {
  const context = "Space sound";
  const sound = record(value, context);
  exactKeys(
    sound,
    ["soundId", "name", "emoji", "durationMs", "bytes", "uploaderAccountId", "createdAtMs", "available"],
    context,
  );
  assertScopedId(sound.soundId, `${context} soundId`);
  assertNonEmptyString(sound.name, `${context} name`);
  assertOptionalEmoji(sound.emoji, `${context} emoji`);
  assertClipDuration(sound.durationMs, `${context} durationMs`);
  assertSafeCount(sound.bytes, `${context} bytes`);
  assertScopedId(sound.uploaderAccountId, `${context} uploaderAccountId`);
  assertSafeCount(sound.createdAtMs, `${context} createdAtMs`);
  assertBoolean(sound.available, `${context} available`);
  return {
    soundId: sound.soundId,
    name: sound.name,
    emoji: sound.emoji,
    durationMs: sound.durationMs,
    bytes: sound.bytes,
    uploaderAccountId: sound.uploaderAccountId,
    createdAtMs: sound.createdAtMs,
    available: sound.available,
  };
}

function parseSpaceSounds(value: unknown): SpaceSound[] {
  const sounds = array(value, "Space sounds").map(parseSpaceSound);
  if (sounds.length > SPACE_SOUND_PACK_MAX) throw new BridgeValidationError("Space sounds is invalid");
  return sounds;
}

function parseDefaultSound(value: unknown): DefaultSound {
  const context = "Default sound";
  const sound = record(value, context);
  exactKeys(sound, ["id", "key", "emoji", "durationMs", "available"], context);
  assertDefaultSoundId(sound.id, `${context} id`);
  assertNonEmptyString(sound.key, `${context} key`);
  assertNonEmptyString(sound.emoji, `${context} emoji`);
  if (sound.durationMs !== null) assertClipDuration(sound.durationMs, `${context} durationMs`);
  assertBoolean(sound.available, `${context} available`);
  // A shipped file always has a length; a missing one has none.
  if (sound.available && sound.durationMs === null) {
    throw new BridgeValidationError(`${context} durationMs is invalid`);
  }
  return {
    id: sound.id,
    key: sound.key,
    emoji: sound.emoji,
    durationMs: sound.durationMs,
    available: sound.available,
  };
}

function parseDefaultPack(value: unknown): DefaultSound[] {
  const sounds = array(value, "Default pack").map(parseDefaultSound);
  if (new Set(sounds.map((sound) => sound.id)).size !== sounds.length) {
    throw new BridgeValidationError("Default pack is invalid");
  }
  return sounds;
}

function parsePeerSetting(value: unknown, field: string): SoundboardPeerSetting {
  const setting = record(value, field);
  exactKeys(setting, ["muted", "gainPercent"], field);
  assertBoolean(setting.muted, `${field} muted`);
  assertGainPercent(setting.gainPercent, `${field} gainPercent`);
  return { muted: setting.muted, gainPercent: setting.gainPercent };
}

export function parseSoundboardSettings(value: unknown): SoundboardSettings {
  const context = "Soundboard settings";
  const settings = record(value, context);
  exactKeys(settings, ["muted", "gainPercent", "peers"], context);
  assertBoolean(settings.muted, `${context} muted`);
  assertGainPercent(settings.gainPercent, `${context} gainPercent`);
  const peers: Record<string, SoundboardPeerSetting> = {};
  for (const [accountId, setting] of Object.entries(record(settings.peers, `${context} peers`))) {
    assertScopedId(accountId, `${context} peer`);
    peers[accountId] = parsePeerSetting(setting, `${context} peer`);
  }
  return { muted: settings.muted, gainPercent: settings.gainPercent, peers };
}

function parseFavourites(value: unknown): SoundRef[] {
  return array(value, "Soundboard favourites").map((ref) => parseSoundRef(ref, "favourite"));
}

function parseAddResult(value: unknown): SoundboardAddResult {
  const context = "Space sound add result";
  const result = record(value, context);
  exactKeys(result, ["soundId", "measuredLufs", "appliedGainDb"], context);
  assertScopedId(result.soundId, `${context} soundId`);
  assertFiniteNumber(result.measuredLufs, `${context} measuredLufs`);
  assertFiniteNumber(result.appliedGainDb, `${context} appliedGainDb`);
  return {
    soundId: result.soundId,
    measuredLufs: result.measuredLufs,
    appliedGainDb: result.appliedGainDb,
  };
}

function parseNothing(value: unknown): void {
  if (value !== null && value !== undefined) {
    throw new BridgeValidationError("Soundboard response is invalid");
  }
}

export function parseSoundboardPlayed(value: unknown): SoundboardPlayed {
  const context = "Soundboard played event";
  const event = record(value, context);
  exactKeys(event, ["senderAccountId", "sound", "personal", "local", "muted", "pending"], context);
  assertScopedId(event.senderAccountId, `${context} senderAccountId`);
  const sound = parseSoundRef(event.sound, `${context} sound`);
  const personal = parsePersonalPlayed(event.personal, `${context} personal`);
  if ((sound.kind === "personal") !== (personal !== null)) {
    throw new BridgeValidationError(`${context} personal is invalid`);
  }
  assertBoolean(event.local, `${context} local`);
  assertBoolean(event.muted, `${context} muted`);
  assertBoolean(event.pending, `${context} pending`);
  return {
    senderAccountId: event.senderAccountId,
    sound,
    personal,
    local: event.local,
    muted: event.muted,
    pending: event.pending,
  };
}

function assertTrim(trimStartMs: number, trimEndMs: number): void {
  assertSafeCount(trimStartMs, "trimStartMs");
  assertSafeCount(trimEndMs, "trimEndMs");
  const length = trimEndMs - trimStartMs;
  if (length < SOUND_CLIP_MIN_MS || length > SOUND_CLIP_MAX_MS) {
    throw new BridgeValidationError("trimEndMs is invalid");
  }
}

/** `settings` as the host takes them: checked and copied. */
function settingsArgument(settings: SoundboardSettings): SoundboardSettings {
  return parseSoundboardSettings({
    muted: settings.muted,
    gainPercent: settings.gainPercent,
    peers: { ...settings.peers },
  });
}

export async function soundboardDefaultPack(): Promise<DefaultSound[]> {
  return invoke<unknown>("soundboard_default_pack").then(parseDefaultPack);
}

export async function scopedSpaceSounds(spaceId: string): Promise<SpaceSound[]> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_space_sounds", { spaceId }).then(parseSpaceSounds);
}

export async function scopedAddSpaceSound(upload: SpaceSoundUpload): Promise<SoundboardAddResult> {
  const { spaceId, name, emoji, sourceBase64, trimStartMs, trimEndMs } = upload;
  assertScopedId(spaceId, "spaceId");
  assertSoundName(name, "name");
  assertOptionalEmoji(emoji, "emoji");
  assertNonEmptyString(sourceBase64, "sourceBase64");
  assertTrim(trimStartMs, trimEndMs);
  return invoke<unknown>("scoped_add_space_sound", {
    spaceId,
    name,
    emoji,
    sourceBase64,
    trimStartMs,
    trimEndMs,
  }).then(parseAddResult);
}

export async function scopedUpdateSpaceSound(
  spaceId: string,
  soundId: string,
  name: string,
  emoji: string | null,
): Promise<void> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(soundId, "soundId");
  assertSoundName(name, "name");
  assertOptionalEmoji(emoji, "emoji");
  return invoke<unknown>("scoped_update_space_sound", { spaceId, soundId, name, emoji }).then(
    parseNothing,
  );
}

export async function scopedRemoveSpaceSound(spaceId: string, soundId: string): Promise<void> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(soundId, "soundId");
  return invoke<unknown>("scoped_remove_space_sound", { spaceId, soundId }).then(parseNothing);
}

/** Whether the Space's members may play their own "My sounds" in its calls: true unless the
 *  Space turned them off. */
export async function scopedSpacePersonalSounds(spaceId: string): Promise<boolean> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_space_personal_sounds", { spaceId }).then((value) => {
    assertBoolean(value, "Space personal sounds response");
    return value;
  });
}

/** Lets the Space's members play their own sounds in its calls, or stops them. */
export async function scopedSetSpacePersonalSounds(spaceId: string, allowed: boolean): Promise<void> {
  assertScopedId(spaceId, "spaceId");
  assertBoolean(allowed, "allowed");
  return invoke<unknown>("scoped_set_space_personal_sounds", { spaceId, allowed }).then(parseNothing);
}

/** Downloads the clip to this device. */
export async function scopedFetchSpaceSound(spaceId: string, soundId: string): Promise<void> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(soundId, "soundId");
  return invoke<unknown>("scoped_fetch_space_sound", { spaceId, soundId }).then(parseNothing);
}

/** The account's own library, with which clips this device holds. */
export async function personalSounds(): Promise<PersonalSound[]> {
  return invoke<unknown>("personal_sounds").then(parsePersonalSounds);
}

export async function addPersonalSound(upload: PersonalSoundUpload): Promise<PersonalSound> {
  const { name, emoji, sourceBase64, trimStartMs, trimEndMs } = upload;
  assertSoundName(name, "name");
  assertOptionalEmoji(emoji, "emoji");
  assertNonEmptyString(sourceBase64, "sourceBase64");
  assertTrim(trimStartMs, trimEndMs);
  return invoke<unknown>("add_personal_sound", { name, emoji, sourceBase64, trimStartMs, trimEndMs })
    .then(parsePersonalSound);
}

export async function updatePersonalSound(clipHash: string, name: string, emoji: string | null): Promise<void> {
  assertScopedId(clipHash, "clipHash");
  assertSoundName(name, "name");
  assertOptionalEmoji(emoji, "emoji");
  return invoke<unknown>("update_personal_sound", { clipHash, name, emoji }).then(parseNothing);
}

export async function removePersonalSound(clipHash: string): Promise<void> {
  assertScopedId(clipHash, "clipHash");
  return invoke<unknown>("remove_personal_sound", { clipHash }).then(parseNothing);
}

/** Fetches a library clip this device lacks from the account's other devices. */
export async function fetchPersonalSound(clipHash: string): Promise<void> {
  assertScopedId(clipHash, "clipHash");
  return invoke<unknown>("fetch_personal_sound", { clipHash }).then(parseNothing);
}

/** Hands on every well-formed `soundboard-personal-clip` event. */
export function listenForPersonalClips(onClip: (event: PersonalClipEvent) => void): Promise<UnlistenFn> {
  return listen<unknown>(SOUNDBOARD_PERSONAL_CLIP_EVENT, (event) => {
    let parsed: PersonalClipEvent;
    try {
      parsed = parsePersonalClipEvent(event.payload);
    } catch {
      return;
    }
    onClip(parsed);
  });
}

/** Plays `sound` for everyone in the current call. */
export async function soundboardPlay(sound: SoundRef): Promise<void> {
  return invoke<unknown>("soundboard_play", { sound: soundRefArgument(sound) }).then(parseNothing);
}

/** A started preview: how long it plays, for the stop control. */
export interface SoundboardPreview {
  durationMs: number;
}

function parseSoundboardPreview(value: unknown): SoundboardPreview {
  const preview = record(value, "Soundboard preview");
  exactKeys(preview, ["durationMs"], "Soundboard preview");
  assertClipDuration(preview.durationMs, "Soundboard preview durationMs");
  return { durationMs: preview.durationMs };
}

/** Plays `sound` on this device only: through the call, or on its own output outside one. */
export async function soundboardPreview(sound: SoundRef): Promise<SoundboardPreview> {
  return invoke<unknown>("soundboard_preview", { sound: soundRefArgument(sound) }).then(
    parseSoundboardPreview,
  );
}

/** Stops this device's preview. */
export async function soundboardStopPreview(): Promise<void> {
  return invoke<unknown>("soundboard_stop_preview").then(parseNothing);
}

/** Plays the chosen part of an upload's file on this device, before it is saved. */
export async function soundboardPreviewSource(
  sourceBase64: string,
  trimStartMs: number,
  trimEndMs: number,
): Promise<SoundboardPreview> {
  assertNonEmptyString(sourceBase64, "sourceBase64");
  assertTrim(trimStartMs, trimEndMs);
  return invoke<unknown>("soundboard_preview_source", {
    sourceBase64,
    trimStartMs,
    trimEndMs,
  }).then(parseSoundboardPreview);
}

export async function soundboardSettings(): Promise<SoundboardSettings> {
  return invoke<unknown>("soundboard_settings").then(parseSoundboardSettings);
}

export async function soundboardSetSettings(
  settings: SoundboardSettings,
): Promise<SoundboardSettings> {
  return invoke<unknown>("soundboard_set_settings", {
    settings: settingsArgument(settings),
  }).then(parseSoundboardSettings);
}

export async function soundboardFavourites(): Promise<SoundRef[]> {
  return invoke<unknown>("soundboard_favourites").then(parseFavourites);
}

export async function soundboardSetFavourites(favourites: readonly SoundRef[]): Promise<SoundRef[]> {
  return invoke<unknown>("soundboard_set_favourites", {
    favourites: favourites.map(soundRefArgument),
  }).then(parseFavourites);
}

/** Hands on every well-formed `soundboard-played` event. */
export function listenForSoundboardPlayed(
  onPlayed: (event: SoundboardPlayed) => void,
): Promise<UnlistenFn> {
  return listen<unknown>(SOUNDBOARD_PLAYED_EVENT, (event) => {
    let parsed: SoundboardPlayed;
    try {
      parsed = parseSoundboardPlayed(event.payload);
    } catch {
      return;
    }
    onPlayed(parsed);
  });
}
