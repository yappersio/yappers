// The default sound pack as the UI names and credits it (design 2026-11-18 soundboard.md 5.2,
// with the coordinator's licence decisions). The host owns which files exist and how long they
// are (`soundboard_default_pack`); this manifest owns each id's catalog key (the name is
// `voice.soundboard.default.<key>`), a fallback emoji and the licence line the credits list
// shows. Ids are stable: 1 to 14. Freesound entries are Creative Commons 0; the rest are our
// own recordings or our own synthesis, with no third-party material.

export type DefaultSoundKey =
  | "airhorn"
  | "rimshot"
  | "sadTrombone"
  | "crickets"
  | "recordScratch"
  | "applause"
  | "bonk"
  | "bassDrop"
  | "wow"
  | "laughTrack"
  | "ding"
  | "failBuzzer"
  | "drumroll"
  | "crowdCheer";

export type DefaultSoundCredit =
  /** A Freesound upload under Creative Commons 0; `author` as the page names them. */
  | { kind: "freesound"; soundNumber: number; author: string | null }
  | { kind: "ownRecording" }
  | { kind: "ownSynthesis" };

export interface DefaultSoundManifestEntry {
  id: number;
  key: DefaultSoundKey;
  emoji: string;
  credit: DefaultSoundCredit;
}

const freesound = (soundNumber: number, author: string | null): DefaultSoundCredit => ({
  kind: "freesound",
  soundNumber,
  author,
});

export const DEFAULT_SOUND_PACK: readonly DefaultSoundManifestEntry[] = [
  { id: 1, key: "airhorn", emoji: "\u{1F4EF}", credit: freesound(414208, "jacksonacademyashmore") },
  { id: 2, key: "rimshot", emoji: "\u{1F941}", credit: freesound(256959, "jmayoff") },
  { id: 3, key: "sadTrombone", emoji: "\u{1F3BA}", credit: { kind: "ownRecording" } },
  { id: 4, key: "crickets", emoji: "\u{1F997}", credit: freesound(437026, null) },
  { id: 5, key: "recordScratch", emoji: "\u{1F4BF}", credit: { kind: "ownSynthesis" } },
  { id: 6, key: "applause", emoji: "\u{1F44F}", credit: freesound(277020, "Sandermotions") },
  { id: 7, key: "bonk", emoji: "\u{1F528}", credit: { kind: "ownRecording" } },
  { id: 8, key: "bassDrop", emoji: "\u{1F4A5}", credit: freesound(149837, "pepe2") },
  { id: 9, key: "wow", emoji: "\u{1F62E}", credit: { kind: "ownRecording" } },
  { id: 10, key: "laughTrack", emoji: "\u{1F602}", credit: { kind: "ownRecording" } },
  { id: 11, key: "ding", emoji: "\u{1F514}", credit: freesound(173932, "JohnsonBrandEditing") },
  { id: 12, key: "failBuzzer", emoji: "\u{274C}", credit: freesound(493163, "Breviceps") },
  { id: 13, key: "drumroll", emoji: "\u{1FA98}", credit: { kind: "ownSynthesis" } },
  { id: 14, key: "crowdCheer", emoji: "\u{1F389}", credit: freesound(139972, "jessepash") },
];

const BY_ID = new Map(DEFAULT_SOUND_PACK.map((entry) => [entry.id, entry]));

/** The manifest entry of default sound `id`; `null` for an id this build does not know. */
export function defaultSoundEntry(id: number): DefaultSoundManifestEntry | null {
  return BY_ID.get(id) ?? null;
}

/** A Freesound credit's page, as the credits list prints it. */
export function freesoundPage(soundNumber: number): string {
  return `freesound.org/s/${soundNumber}`;
}
