// What the soundboard panel shows, pure (design 2026-11-18 soundboard.md 2.6 and 6.2): which pack
// tabs a call offers, every tile of a tab with its state, the favourites a call can resolve, the
// search filter and the grid's arrow keys. A direct call offers the default pack and the default
// favourites only; a Space or group call adds its own pack and shows a favourite from another
// Space disabled ("Not available to everyone in this call"), never dropped silently. "My sounds"
// (the account's own library) is a tab in every call: a personal sound plays anywhere, a Space's
// call only while the Space allows them.

import type { DefaultSound, PersonalSound, SoundRef, SpaceSound } from "../../bridge/soundboardBridge";
import { defaultSoundEntry, type DefaultSoundKey } from "./defaultPack";

export type SoundboardTab = "space" | "personal" | "default" | "favourites";

/** The call the panel plays into: a direct call, or a Space's (a group's) voice channel. */
export type SoundboardScope = { kind: "dm" } | { kind: "space"; spaceId: string };

/** A pack tab shows its search field above this many sounds. */
export const SEARCH_THRESHOLD = 12;

export function soundRefKey(ref: SoundRef): string {
  if (ref.kind === "default") return `default:${ref.id}`;
  if (ref.kind === "space") return `space:${ref.spaceId}:${ref.soundId}`;
  return `personal:${ref.ownerAccountId}:${ref.clipHash}`;
}

export function soundboardTabs(scope: SoundboardScope): SoundboardTab[] {
  return scope.kind === "dm"
    ? ["personal", "default", "favourites"]
    : ["space", "personal", "default", "favourites"];
}

/** The local account's own library, as the panel reads it. */
export interface PersonalLibrary {
  ownerAccountId: string;
  sounds: readonly PersonalSound[];
  /** The call lets personal sounds play (a Space may turn them off). */
  allowed: boolean;
}

/** Whether the call `scope` lets the person play their own sounds: a direct call always does, a
 * Space (or group) unless it turned them off. A Space whose setting is not read yet allows them,
 * as one that never set it does; the host checks again at play time. */
export function personalSoundsAllowed(
  scope: SoundboardScope,
  allowedBySpace: Readonly<Record<string, boolean>>,
): boolean {
  return scope.kind === "dm" || (allowedBySpace[scope.spaceId] ?? true);
}

/** The library's tiles, in the order the sounds were added. */
export function personalTiles(library: PersonalLibrary, favourites: readonly SoundRef[]): SoundTile[] {
  const starred = favouriteSet(favourites);
  return library.sounds.map((sound) => personalTile(library, sound, starred));
}

function personalTile(library: PersonalLibrary, sound: PersonalSound, starred: ReadonlySet<string>): SoundTile {
  const ref: SoundRef = { kind: "personal", ownerAccountId: library.ownerAccountId, clipHash: sound.clipHash };
  const key = soundRefKey(ref);
  return {
    key,
    ref,
    defaultKey: null,
    userName: sound.name,
    emoji: sound.emoji,
    durationMs: sound.durationMs,
    shipped: true,
    held: sound.available,
    reachable: library.allowed,
    favourite: starred.has(key),
  };
}

export interface SoundTile {
  key: string;
  ref: SoundRef;
  /** A default sound's catalog key; `null` for a Space sound. */
  defaultKey: DefaultSoundKey | null;
  /** A Space sound's own name, typed by a member; `null` for a default sound or an unknown one. */
  userName: string | null;
  emoji: string | null;
  durationMs: number | null;
  /** The file exists: a default sound has shipped (always true for a Space sound). */
  shipped: boolean;
  /** This device holds the clip. */
  held: boolean;
  /** Everyone in the call can play it: false for a favourite from another Space. */
  reachable: boolean;
  favourite: boolean;
}

export type SoundTileState =
  | "ready"
  | "remote"
  | "downloading"
  | "comingSoon"
  | "unavailable"
  | "playing"
  | "cooldown";

/** The tile's state, the first that applies in this order. */
export function soundTileState(
  tile: SoundTile,
  live: { fetching: ReadonlySet<string>; playingKey: string | null; coolingDown: boolean },
): SoundTileState {
  if (!tile.reachable) return "unavailable";
  if (!tile.shipped) return "comingSoon";
  if (live.fetching.has(tile.key)) return "downloading";
  if (!tile.held) return "remote";
  if (live.playingKey === tile.key) return "playing";
  if (live.coolingDown) return "cooldown";
  return "ready";
}

/** Whether pressing the tile plays it (a remote tile downloads first, then plays). */
export function soundTilePlays(state: SoundTileState): boolean {
  return state === "ready" || state === "playing";
}

function favouriteSet(favourites: readonly SoundRef[]): Set<string> {
  return new Set(favourites.map(soundRefKey));
}

export function defaultTiles(
  pack: readonly DefaultSound[],
  favourites: readonly SoundRef[],
): SoundTile[] {
  const starred = favouriteSet(favourites);
  return pack.map((sound) => defaultTile(sound, starred));
}

function defaultTile(sound: DefaultSound, starred: ReadonlySet<string>): SoundTile {
  const ref: SoundRef = { kind: "default", id: sound.id };
  const entry = defaultSoundEntry(sound.id);
  const key = soundRefKey(ref);
  return {
    key,
    ref,
    defaultKey: entry?.key ?? null,
    userName: null,
    emoji: sound.emoji,
    durationMs: sound.durationMs,
    shipped: sound.available,
    held: sound.available,
    reachable: true,
    favourite: starred.has(key),
  };
}

export function spaceTiles(
  spaceId: string,
  pack: readonly SpaceSound[],
  favourites: readonly SoundRef[],
  reachable = true,
): SoundTile[] {
  const starred = favouriteSet(favourites);
  return pack.map((sound) => spaceTile(spaceId, sound, starred, reachable));
}

function spaceTile(
  spaceId: string,
  sound: SpaceSound,
  starred: ReadonlySet<string>,
  reachable: boolean,
): SoundTile {
  const ref: SoundRef = { kind: "space", spaceId, soundId: sound.soundId };
  const key = soundRefKey(ref);
  return {
    key,
    ref,
    defaultKey: null,
    userName: sound.name,
    emoji: sound.emoji,
    durationMs: sound.durationMs,
    shipped: true,
    held: sound.available,
    reachable,
    favourite: starred.has(key),
  };
}

/**
 * The favourites the call offers, in the order they were starred: default sounds always; in a
 * Space call that Space's sounds, and another Space's shown unreachable; in a direct call no
 * Space sound at all. A favourite whose sound is gone from its pack is left out; one from another
 * Space whose pack this device has not read stays, unnamed.
 */
export function favouriteTiles(
  scope: SoundboardScope,
  favourites: readonly SoundRef[],
  defaultPack: readonly DefaultSound[],
  spacePacks: Readonly<Record<string, readonly SpaceSound[] | undefined>>,
  personal: PersonalLibrary | null = null,
): SoundTile[] {
  const starred = favouriteSet(favourites);
  const tiles: SoundTile[] = [];
  for (const ref of favourites) {
    if (ref.kind === "default") {
      const sound = defaultPack.find((candidate) => candidate.id === ref.id);
      if (sound !== undefined) tiles.push(defaultTile(sound, starred));
      continue;
    }
    if (ref.kind === "personal") {
      // Only the library on this account resolves; a removed sound leaves the list.
      if (personal === null || ref.ownerAccountId !== personal.ownerAccountId) continue;
      const sound = personal.sounds.find((candidate) => candidate.clipHash === ref.clipHash);
      if (sound !== undefined) tiles.push(personalTile(personal, sound, starred));
      continue;
    }
    if (scope.kind === "dm") continue;
    const here = ref.spaceId === scope.spaceId;
    const pack = spacePacks[ref.spaceId];
    const sound = pack?.find((candidate) => candidate.soundId === ref.soundId);
    if (sound !== undefined) {
      tiles.push(spaceTile(ref.spaceId, sound, starred, here));
    } else if (!here && pack === undefined) {
      tiles.push({
        key: soundRefKey(ref),
        ref,
        defaultKey: null,
        userName: null,
        emoji: null,
        durationMs: null,
        shipped: true,
        held: false,
        reachable: false,
        favourite: true,
      });
    }
  }
  return tiles;
}

/** `favourites` with `ref` starred (appended) or unstarred. */
export function toggledFavourites(favourites: readonly SoundRef[], ref: SoundRef): SoundRef[] {
  const key = soundRefKey(ref);
  return favourites.some((candidate) => soundRefKey(candidate) === key)
    ? favourites.filter((candidate) => soundRefKey(candidate) !== key)
    : [...favourites, ref];
}

/** The tiles whose shown name contains `query`, ignoring case by `locale`'s rules. */
export function filterSoundTiles(
  tiles: readonly SoundTile[],
  query: string,
  nameOf: (tile: SoundTile) => string,
  locale: string,
): SoundTile[] {
  const needle = query.trim().toLocaleLowerCase(locale);
  if (needle.length === 0) return [...tiles];
  return tiles.filter((tile) => nameOf(tile).toLocaleLowerCase(locale).includes(needle));
}

/**
 * Where an arrow, Home or End key moves the focus in a grid of `count` tiles `columns` wide;
 * `null` for any other key. Moves stop at the edges, never wrap.
 */
export function soundGridMove(
  index: number,
  key: string,
  count: number,
  columns: number,
): number | null {
  if (count === 0) return null;
  const last = count - 1;
  switch (key) {
    case "ArrowRight":
      return Math.min(index + 1, last);
    case "ArrowLeft":
      return Math.max(index - 1, 0);
    case "ArrowDown":
      return index + columns <= last ? index + columns : index;
    case "ArrowUp":
      return index - columns >= 0 ? index - columns : index;
    case "Home":
      return 0;
    case "End":
      return last;
    default:
      return null;
  }
}

/** Whole seconds left until `untilMs`, at least 1 while it lies ahead; 0 once it has passed. */
export function secondsLeft(untilMs: number, nowMs: number): number {
  return untilMs > nowMs ? Math.ceil((untilMs - nowMs) / 1000) : 0;
}

/** The pad bank's columns on a desktop: four across (a 4 x 4 bank). */
export const PAD_COLUMNS = 4;
/** On a phone three across, so a pad stays thumb-sized with room for a two-line name. */
export const PHONE_PAD_COLUMNS = 3;
/** The rows a manager's bank of this Space's sounds fills at the least, so it reads as a bank. */
export const PAD_BANK_ROWS = 4;

/** One pad of the bank: a sound, an empty pad that adds a sound, or a plain empty pad. */
export type PadSlot =
  | { kind: "sound"; key: string; tile: SoundTile }
  | { kind: "add"; key: string }
  | { kind: "blank"; key: string };

/**
 * The pads a bank shows: every tile, then empty pads to fill at least `minPads` and the last row,
 * so the grid stays a whole rectangle. The first `addable` empty pads add a sound (a
 * `manage_sounds` holder's own pack while it has room); the rest are blank.
 */
export function padSlots(
  tiles: readonly SoundTile[],
  columns: number,
  { minPads = 0, addable = 0 }: { minPads?: number; addable?: number } = {},
): PadSlot[] {
  const width = Math.max(1, Math.floor(columns));
  const wanted = Math.max(tiles.length, minPads);
  const total = Math.ceil(wanted / width) * width;
  const slots: PadSlot[] = tiles.map((tile) => ({ kind: "sound", key: tile.key, tile }));
  for (let index = tiles.length; index < total; index += 1) {
    const add = index - tiles.length < addable;
    slots.push({ kind: add ? "add" : "blank", key: `${add ? "add" : "blank"}:${index}` });
  }
  return slots;
}

/**
 * How far a timed mark (a play, a cooldown) has run at `nowMs`, for the pad's own meter: its
 * length and the part already past, both in milliseconds, so the meter runs on in CSS without a
 * render per frame. `null` once it has ended or when it has no length.
 */
export function timedMark(
  mark: { fromMs: number; untilMs: number } | null,
  nowMs: number,
): { lengthMs: number; pastMs: number } | null {
  if (mark === null || mark.untilMs <= nowMs) return null;
  const lengthMs = mark.untilMs - mark.fromMs;
  if (lengthMs <= 0) return null;
  return { lengthMs, pastMs: Math.min(lengthMs, Math.max(0, nowMs - mark.fromMs)) };
}
