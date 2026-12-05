// The default sound pack as the UI names and credits it (design 2026-11-18 soundboard.md 5.2).
// Every clip is our own synthesis (tools/soundboard/make_default_sounds.py), original work, CC0. The host owns which files exist and how long they
// are (`soundboard_default_pack`); this manifest owns each id's catalog key (the name is
// `voice.soundboard.default.<key>`), a fallback emoji. Ids are stable: 1 to 14.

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

export interface DefaultSoundManifestEntry {
  id: number;
  key: DefaultSoundKey;
  emoji: string;
}

export const DEFAULT_SOUND_PACK: readonly DefaultSoundManifestEntry[] = [
  { id: 1, key: "airhorn", emoji: "\u{1F4EF}" },
  { id: 2, key: "rimshot", emoji: "\u{1F941}" },
  { id: 3, key: "sadTrombone", emoji: "\u{1F3BA}" },
  { id: 4, key: "crickets", emoji: "\u{1F997}" },
  { id: 5, key: "recordScratch", emoji: "\u{1F4BF}" },
  { id: 6, key: "applause", emoji: "\u{1F44F}" },
  { id: 7, key: "bonk", emoji: "\u{1F528}" },
  { id: 8, key: "bassDrop", emoji: "\u{1F4A5}" },
  { id: 9, key: "wow", emoji: "\u{1F62E}" },
  { id: 10, key: "laughTrack", emoji: "\u{1F602}" },
  { id: 11, key: "ding", emoji: "\u{1F514}" },
  { id: 12, key: "failBuzzer", emoji: "\u{274C}" },
  { id: 13, key: "drumroll", emoji: "\u{1FA98}" },
  { id: 14, key: "crowdCheer", emoji: "\u{1F389}" },
];

const BY_ID = new Map(DEFAULT_SOUND_PACK.map((entry) => [entry.id, entry]));

/** The manifest entry of default sound `id`; `null` for an id this build does not know. */
export function defaultSoundEntry(id: number): DefaultSoundManifestEntry | null {
  return BY_ID.get(id) ?? null;
}
