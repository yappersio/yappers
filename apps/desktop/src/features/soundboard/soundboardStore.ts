// The soundboard's state on this device (design 2026-11-18 soundboard.md section 6): the local
// settings (master and per-person mute and volume, the call bar's mute being the same value), the
// favourites, the default pack, the Space packs read so far, the clips downloading, the sound
// this device is playing and the play cooldown. One account at a time: `useSoundboardAccount`
// resets everything when the account changes, and an answer that began under another account
// never lands.
//
// Settings and favourites change at once on screen and reach the host one request at a time:
// while one is out, only the newest waiting value is sent next. A refusal puts back the last
// value the host accepted. `soundboard-played` is listened to once while anything that shows
// it is mounted.

import { useEffect } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import { commandErrorCode, commandErrorNumber } from "../../bridge/commandErrors";
import {
  fetchPersonalSound,
  listenForPersonalClips,
  listenForSoundboardPlayed,
  personalSounds,
  scopedFetchSpaceSound,
  scopedSpacePersonalSounds,
  scopedSpaceSounds,
  soundboardDefaultPack,
  soundboardFavourites,
  soundboardPlay,
  soundboardPreview,
  soundboardStopPreview,
  soundboardSetFavourites,
  soundboardSetSettings,
  soundboardSettings,
  type DefaultSound,
  type PersonalClipEvent,
  type PersonalSound,
  type SoundboardPlayed,
  type SoundboardSettings,
  type SoundRef,
  type SpaceSound,
} from "../../bridge/soundboardBridge";
import { soundRefKey } from "./soundboardModel";

export type SoundboardLoad = "idle" | "loading" | "ready" | "error";

export interface SpacePackEntry {
  status: SoundboardLoad;
  sounds: readonly SpaceSound[];
}

export interface SoundboardState {
  accountId: string;
  /** Grows with every account change: an answer lands only under the one it began in. */
  generation: number;
  settings: SoundboardSettings;
  favourites: readonly SoundRef[];
  defaultPack: { status: SoundboardLoad; sounds: readonly DefaultSound[] };
  spacePacks: Readonly<Record<string, SpacePackEntry>>;
  /** Whether each Space read so far lets its members play their own sounds; a Space not in it
   * allows them, as one that never set it does. */
  personalAllowed: Readonly<Record<string, boolean>>;
  /** "My sounds": the account's own library. */
  personal: { status: SoundboardLoad; sounds: readonly PersonalSound[] };
  /** The last personal clip a call asked for that no device answered for, by hash. */
  unreachable: { serial: number; clipHash: string } | null;
  /** Clips downloading, by `soundRefKey`. */
  fetching: ReadonlySet<string>;
  /** The sound this device plays for the call, from when it started until about when it ends. */
  playing: { key: string; fromMs: number; untilMs: number } | null;
  /** The sound this device previews, until about when it ends; a stop clears it. */
  previewing: { key: string; untilMs: number } | null;
  /** Plays wait from `fromMs` until `untilMs` (`soundboard_rate_limited`); `key` is the sound that was refused. */
  cooldown: { key: string; fromMs: number; untilMs: number } | null;
  /** The last play heard or sent, numbered so the same event twice still shows twice. */
  lastPlayed: { serial: number; event: SoundboardPlayed } | null;
  /** The other people in the current call, as its Soundboard button sees them: the voice settings' per-person list. */
  callPeople: readonly SoundboardCallPerson[];
}

export interface SoundboardCallPerson {
  accountId: string;
  name: string;
}

export const DEFAULT_SOUNDBOARD_SETTINGS: SoundboardSettings = {
  muted: false,
  gainPercent: 100,
  peers: {},
};

const NO_FETCHING: ReadonlySet<string> = new Set();

function initial(accountId: string, generation: number): SoundboardState {
  return {
    accountId,
    generation,
    settings: DEFAULT_SOUNDBOARD_SETTINGS,
    favourites: [],
    defaultPack: { status: "idle", sounds: [] },
    spacePacks: {},
    personalAllowed: {},
    personal: { status: "idle", sounds: [] },
    unreachable: null,
    fetching: NO_FETCHING,
    playing: null,
    previewing: null,
    cooldown: null,
    lastPlayed: null,
    callPeople: [],
  };
}

export const soundboardStore = createStore<SoundboardState>()(() => initial("", 0));

export function useSoundboardStore<Selected>(selector: (state: SoundboardState) => Selected): Selected {
  return useStore(soundboardStore, selector);
}

/** A failed command: its code, and how long a rate limit asks to wait. */
export interface SoundboardFailure {
  code: string;
  retryAfterMs: number | null;
}

export function soundboardFailure(error: unknown): SoundboardFailure {
  return { code: commandErrorCode(error), retryAfterMs: commandErrorNumber(error, "retryAfterMs") };
}

/** Runs `work` and applies its answer only while the account it began under is still current. */
async function current<T>(work: () => Promise<T>): Promise<{ ok: true; value: T } | { ok: false; error: unknown } | null> {
  const generation = soundboardStore.getState().generation;
  try {
    const value = await work();
    return soundboardStore.getState().generation === generation ? { ok: true, value } : null;
  } catch (error) {
    return soundboardStore.getState().generation === generation ? { ok: false, error } : null;
  }
}

/** Switches to `accountId` (a new generation) and reads its settings, favourites and default pack. */
function activate(accountId: string): void {
  const generation = soundboardStore.getState().generation + 1;
  soundboardStore.setState(initial(accountId, generation), true);
  Object.assign(settingsLane, { accepted: DEFAULT_SOUNDBOARD_SETTINGS, waiting: null });
  Object.assign(favouritesLane, { accepted: [], waiting: null });
  if (accountId === "") return;
  void current(soundboardSettings).then((result) => {
    if (result?.ok) {
      settingsLane.accepted = result.value;
      soundboardStore.setState({ settings: result.value });
    }
  });
  void current(soundboardFavourites).then((result) => {
    if (result?.ok) {
      favouritesLane.accepted = result.value;
      soundboardStore.setState({ favourites: result.value });
    }
  });
  void loadDefaultPack();
}

/** Keeps the store on the account on screen. */
export function useSoundboardAccount(accountId: string): void {
  useEffect(() => {
    if (soundboardStore.getState().accountId !== accountId) activate(accountId);
  }, [accountId]);
}

export async function loadDefaultPack(): Promise<void> {
  const before = soundboardStore.getState().defaultPack;
  soundboardStore.setState({ defaultPack: { ...before, status: "loading" } });
  const result = await current(soundboardDefaultPack);
  if (result === null) return;
  soundboardStore.setState({
    defaultPack: result.ok
      ? { status: "ready", sounds: result.value }
      : { status: "error", sounds: soundboardStore.getState().defaultPack.sounds },
  });
}

/** Reads (again) the pack of `spaceId`; the sounds already shown stay while it reads. */
export async function loadSpacePack(spaceId: string): Promise<void> {
  const before = soundboardStore.getState().spacePacks[spaceId];
  setSpacePack(spaceId, { status: "loading", sounds: before?.sounds ?? [] });
  const result = await current(() => scopedSpaceSounds(spaceId));
  if (result === null) return;
  const sounds = soundboardStore.getState().spacePacks[spaceId]?.sounds ?? [];
  setSpacePack(spaceId, result.ok ? { status: "ready", sounds: result.value } : { status: "error", sounds });
}

function setSpacePack(spaceId: string, entry: SpacePackEntry): void {
  soundboardStore.setState((state) => ({ spacePacks: { ...state.spacePacks, [spaceId]: entry } }));
}

/** Reads (again) whether `spaceId` lets its members play their own sounds; a failed read keeps
 * what was known. */
export async function loadSpacePersonalSounds(spaceId: string): Promise<void> {
  const result = await current(() => scopedSpacePersonalSounds(spaceId));
  if (result === null || !result.ok) return;
  soundboardStore.setState((state) => ({ personalAllowed: { ...state.personalAllowed, [spaceId]: result.value } }));
}

/** Reads (again) the account's own library; the sounds already shown stay while it reads. */
export async function loadPersonalSounds(): Promise<void> {
  const before = soundboardStore.getState().personal;
  soundboardStore.setState({ personal: { ...before, status: "loading" } });
  const result = await current(personalSounds);
  if (result === null) return;
  soundboardStore.setState({
    personal: result.ok
      ? { status: "ready", sounds: result.value }
      : { status: "error", sounds: soundboardStore.getState().personal.sounds },
  });
}

/** Fetches one of the library's clips from the account's other devices, then reads the library
 * again so the tile turns ready. */
export async function fetchPersonalClip(ref: SoundRef & { kind: "personal" }): Promise<SoundboardFailure | null> {
  const key = soundRefKey(ref);
  if (soundboardStore.getState().fetching.has(key)) return null;
  setFetching(key, true);
  const result = await current(() => fetchPersonalSound(ref.clipHash));
  if (result === null) return null;
  setFetching(key, false);
  if (!result.ok) return soundboardFailure(result.error);
  await loadPersonalSounds();
  return null;
}

/** Downloads a Space sound's clip, then reads its pack again so the tile turns ready. */
export async function fetchSpaceSound(spaceId: string, soundId: string): Promise<SoundboardFailure | null> {
  const key = soundRefKey({ kind: "space", spaceId, soundId });
  if (soundboardStore.getState().fetching.has(key)) return null;
  setFetching(key, true);
  const result = await current(() => scopedFetchSpaceSound(spaceId, soundId));
  if (result === null) return null;
  setFetching(key, false);
  if (!result.ok) return soundboardFailure(result.error);
  await loadSpacePack(spaceId);
  return null;
}

function setFetching(key: string, on: boolean): void {
  soundboardStore.setState((state) => {
    const fetching = new Set(state.fetching);
    if (on) fetching.add(key);
    else fetching.delete(key);
    return { fetching };
  });
}

/** Plays `ref` for the call; a rate limit starts the cooldown instead. */
export async function playSound(ref: SoundRef, durationMs: number | null): Promise<SoundboardFailure | null> {
  const key = soundRefKey(ref);
  const cooldown = soundboardStore.getState().cooldown;
  if (cooldown !== null && cooldown.untilMs > Date.now()) return null;
  const result = await current(() => soundboardPlay(ref));
  if (result === null) return null;
  if (result.ok) {
    markPlaying(key, durationMs);
    return null;
  }
  const failure = soundboardFailure(result.error);
  if (failure.code === "soundboard_rate_limited") {
    const fromMs = Date.now();
    soundboardStore.setState({ cooldown: { key, fromMs, untilMs: fromMs + (failure.retryAfterMs ?? 2_000) } });
    return null;
  }
  return failure;
}

/** Previews `ref` on this device; a second preview replaces the first. */
export async function previewSound(ref: SoundRef): Promise<SoundboardFailure | null> {
  const result = await current(() => soundboardPreview(ref));
  if (result === null) return null;
  if (!result.ok) return soundboardFailure(result.error);
  soundboardStore.setState({
    previewing: { key: soundRefKey(ref), untilMs: Date.now() + result.value.durationMs },
  });
  return null;
}

/** Stops this device's preview. */
export async function stopPreview(): Promise<SoundboardFailure | null> {
  soundboardStore.setState({ previewing: null });
  const result = await current(() => soundboardStopPreview());
  return result === null || result.ok ? null : soundboardFailure(result.error);
}

/** How long a sound with no known length shows as playing. */
const PLAYING_FALLBACK_MS = 1_500;

function markPlaying(key: string, durationMs: number | null): void {
  const fromMs = Date.now();
  soundboardStore.setState({ playing: { key, fromMs, untilMs: fromMs + (durationMs ?? PLAYING_FALLBACK_MS) } });
}

/** Clears a playing mark or a cooldown whose time has passed. */
export function expireSoundboardTimers(nowMs: number): void {
  const { playing, previewing, cooldown } = soundboardStore.getState();
  if (playing !== null && playing.untilMs <= nowMs) soundboardStore.setState({ playing: null });
  if (previewing !== null && previewing.untilMs <= nowMs) soundboardStore.setState({ previewing: null });
  if (cooldown !== null && cooldown.untilMs <= nowMs) soundboardStore.setState({ cooldown: null });
}

/** One value sent at a time; only the newest waiting value goes next. */
interface Lane<Value> {
  accepted: Value;
  sending: boolean;
  waiting: Value | null;
}

const settingsLane: Lane<SoundboardSettings> = { accepted: DEFAULT_SOUNDBOARD_SETTINGS, sending: false, waiting: null };
const favouritesLane: Lane<readonly SoundRef[]> = { accepted: [], sending: false, waiting: null };

async function drain<Value>(
  lane: Lane<Value>,
  send: (value: Value) => Promise<Value>,
  show: (value: Value) => void,
  onFailure: (failure: SoundboardFailure) => void,
): Promise<void> {
  if (lane.sending) return;
  lane.sending = true;
  try {
    while (lane.waiting !== null) {
      const value = lane.waiting;
      lane.waiting = null;
      const result = await current(() => send(value));
      if (result === null) {
        lane.waiting = null;
        return;
      }
      if (result.ok) {
        lane.accepted = result.value;
        if (lane.waiting === null) show(result.value);
      } else {
        lane.waiting = null;
        show(lane.accepted);
        onFailure(soundboardFailure(result.error));
      }
    }
  } finally {
    lane.sending = false;
  }
}

/** Shows `settings` at once; `commit` sends them (a slider sends on release). */
export function setSoundboardSettings(
  settings: SoundboardSettings,
  commit: boolean,
  onFailure: (failure: SoundboardFailure) => void,
): void {
  soundboardStore.setState({ settings });
  if (!commit) return;
  settingsLane.waiting = settings;
  void drain(settingsLane, soundboardSetSettings, (value) => soundboardStore.setState({ settings: value }), onFailure);
}

export function setSoundboardFavourites(
  favourites: readonly SoundRef[],
  onFailure: (failure: SoundboardFailure) => void,
): void {
  soundboardStore.setState({ favourites });
  favouritesLane.waiting = favourites;
  void drain(favouritesLane, soundboardSetFavourites, (value) => soundboardStore.setState({ favourites: value }), onFailure);
}

/** How many mounted callers hold the call's people (the call bar's button, the voice panel's). */
let callPeopleHolders = 0;

/** Publishes the current call's other people while `people` is mounted; none after. */
export function useSoundboardCallPeople(people: readonly SoundboardCallPerson[]): void {
  const key = people.map((person) => `${person.accountId}:${person.name}`).join("|");
  useEffect(() => {
    callPeopleHolders += 1;
    soundboardStore.setState({ callPeople: people });
    return () => {
      callPeopleHolders -= 1;
      // The call bar and the voice panel both hold the list: it clears with the last of them.
      if (callPeopleHolders === 0) soundboardStore.setState({ callPeople: [] });
    };
  }, [key]);
}

let listeners = 0;
let unlisten: Promise<() => void> | null = null;
let serial = 0;

function heard(event: SoundboardPlayed): void {
  serial += 1;
  soundboardStore.setState({ lastPlayed: { serial, event } });
}

/** A personal clip a call asked for came, or no device that holds it answered. */
function clipEnded(event: PersonalClipEvent): void {
  if (event.outcome !== "unreachable") return;
  serial += 1;
  soundboardStore.setState({ unreachable: { serial, clipHash: event.clipHash } });
}

/** Listens to `soundboard-played` and `soundboard-personal-clip` while the caller is mounted
 * (one listener of each for every caller). */
export function useSoundboardPlayedEvents(): void {
  useEffect(() => {
    listeners += 1;
    if (unlisten === null) {
      const plays = listenForSoundboardPlayed(heard).catch(() => () => {});
      const clips = listenForPersonalClips(clipEnded).catch(() => () => {});
      unlisten = Promise.all([plays, clips]).then(([stopPlays, stopClips]) => () => {
        stopPlays();
        stopClips();
      });
    }
    return () => {
      listeners -= 1;
      if (listeners > 0 || unlisten === null) return;
      const pending = unlisten;
      unlisten = null;
      void pending.then((stop) => stop());
    };
  }, []);
}
