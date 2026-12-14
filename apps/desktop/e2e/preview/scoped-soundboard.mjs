// The soundboard for the scoped preview backend (`src/bridge/soundboardBridge.ts`): the default
// pack (six shipped, the rest still to come, so both tile states show), each Space's pack (Tokyo
// Crew holds a few sounds, one not yet on this device), adding, editing, removing and fetching a
// sound, playing (which answers with the `soundboard-played` event a real call sends), the
// local settings and the favourites. Every answer is shaped as the host shapes it.

import { accountId, hexId, minutesAgo, spaceId } from "./ids.mjs";
import { refuse } from "./scoped-context.mjs";

const SOUNDBOARD_PLAYED_EVENT = "soundboard-played";
const PACK_MAX = 48;

const DEFAULT_PACK = [
  ["airhorn", "\u{1F4EF}", 1_600],
  ["rimshot", "\u{1F941}", 1_200],
  ["sadTrombone", "\u{1F3BA}", 2_500],
  ["crickets", "\u{1F997}", 2_000],
  ["recordScratch", "\u{1F4BF}", 1_600],
  ["applause", "\u{1F44F}", 3_000],
  ["bonk", "\u{1F528}", null],
  ["bassDrop", "\u{1F4A5}", null],
  ["wow", "\u{1F62E}", null],
  ["laughTrack", "\u{1F602}", null],
  ["ding", "\u{1F514}", null],
  ["failBuzzer", "\u{274C}", null],
  ["drumroll", "\u{1FA98}", null],
  ["crowdCheer", "\u{1F389}", null],
].map(([key, emoji, durationMs], index) => ({
  id: index + 1,
  key,
  emoji,
  durationMs,
  available: durationMs !== null,
}));

function sound(space, name, emoji, durationMs, uploader, minutes, available = true) {
  return {
    soundId: hexId(`sound:${space}:${name}`),
    name,
    emoji,
    durationMs,
    bytes: Math.round(durationMs * 16.4),
    uploaderAccountId: accountId(uploader),
    createdAtMs: minutesAgo(minutes),
    available,
  };
}

const TOKYO = spaceId("tokyo");

/** Long names a full pack holds: hyphenated, spaced, Turkish, one unbroken. */
const LONG_NAMES = [
  "beni-sen-mi-sikayet-ettin", "nerde ki abi araban", "öfkesi dinmedi hala", "sikeceklermis",
  "burak cengo theme song", "cikis-yapiyorum", "eeeğeğeğeğeğeğe", "o anlamda degil",
];

/** The `soundboard-panel-48` scenarios fill Tokyo's pack to the 48 a pack holds. */
function fullPack() {
  const params = new URLSearchParams(globalThis.location?.search ?? "");
  return (params.get("scenario") ?? "").startsWith("soundboard-panel-48");
}

function seedPacks() {
  const tokyo = [
    sound("tokyo", "Gong", "\u{1F6CE}\u{FE0F}", 2_400, "deniz", 900),
    sound("tokyo", "Kenji's laugh", "\u{1F923}", 1_800, "kenji", 600),
    sound("tokyo", "Train doors", "\u{1F686}", 3_200, "aiko", 400),
    sound("tokyo", "Victory fanfare", "\u{1F3C6}", 4_600, "deniz", 300, false),
    sound("tokyo", "Boo", null, 900, "aiko", 120),
    sound("tokyo", "Arigato", "\u{1F64F}", 1_100, "kenji", 30),
  ];
  if (fullPack()) {
    for (let index = tokyo.length; index < PACK_MAX; index += 1) {
      const name = `${LONG_NAMES[index % LONG_NAMES.length]} ${index}`.slice(0, 32);
      tokyo.push(sound("tokyo", name, index % 3 === 0 ? null : "\u{1F3B5}", 1_000 + (index * 97) % 7_000, "kenji", 20));
    }
  }
  return new Map([[TOKYO, tokyo]]);
}

/** "My sounds": the preview account's own library, one clip still on another device. */
function seedPersonal() {
  return [
    { name: "Kazoo solo", emoji: "\u{1F3BA}", durationMs: 2_100, available: true },
    { name: "Mic drop", emoji: "\u{1F3A4}", durationMs: 1_400, available: true },
    { name: "beni-sen-mi-sikayet-ettin", emoji: null, durationMs: 7_600, available: false },
  ].map((sound, index) => ({
    clipHash: hexId(`personal:${sound.name}`),
    name: sound.name,
    emoji: sound.emoji,
    durationMs: sound.durationMs,
    bytes: Math.round(sound.durationMs * 6.2),
    addedAtMs: minutesAgo(300 - index * 60),
    available: sound.available,
  }));
}

export function soundboardHandlers(context) {
  const packs = seedPacks();
  let personal = seedPersonal();
  /** Whether each Space lets members play their own sounds; a Space not in it does. */
  const personalAllowed = new Map();
  let settings = { muted: false, gainPercent: 100, peers: {} };
  let favourites = [
    { kind: "default", id: 1 },
    { kind: "space", spaceId: TOKYO, soundId: hexId("sound:tokyo:Gong") },
    { kind: "space", spaceId: spaceId("film-club"), soundId: hexId("sound:film-club:Projector") },
  ];

  function packOf(id) {
    context.memberSpace(id);
    if (!packs.has(id)) packs.set(id, []);
    return packs.get(id);
  }

  function find(id, soundId) {
    const found = packOf(id).find((candidate) => candidate.soundId === soundId);
    if (found === undefined) refuse("sound_not_found");
    return found;
  }

  function assertName(name) {
    if (typeof name !== "string" || name.trim().length === 0 || [...name].length > 32) {
      refuse("scoped_invalid_input");
    }
  }

  function shipped(ref) {
    if (ref.kind === "default") {
      const entry = DEFAULT_PACK.find((candidate) => candidate.id === ref.id);
      if (entry === undefined) refuse("sound_not_found");
      if (!entry.available) refuse("soundboard_unavailable");
      return;
    }
    if (ref.kind === "personal") {
      const entry = personal.find((candidate) => candidate.clipHash === ref.clipHash);
      if (entry === undefined) refuse("sound_not_found");
      if (!entry.available) refuse("soundboard_unavailable");
      return;
    }
    if (!find(ref.spaceId, ref.soundId).available) refuse("soundboard_unavailable");
  }

  return {
    soundboard_default_pack: () => DEFAULT_PACK.map((entry) => ({ ...entry })),
    scoped_space_sounds: ({ spaceId: id }) => packOf(id).map((entry) => ({ ...entry })),
    scoped_add_space_sound(args) {
      const pack = packOf(args.spaceId);
      if (pack.length >= PACK_MAX) refuse("sound_pack_full");
      assertName(args.name);
      const durationMs = args.trimEndMs - args.trimStartMs;
      if (durationMs < 100 || durationMs > 8_000) refuse("sound_clip_too_long");
      const soundId = context.nextId("sound");
      pack.push({
        soundId,
        name: args.name,
        emoji: args.emoji,
        durationMs,
        bytes: Math.round(durationMs * 16.4),
        uploaderAccountId: context.localAccountId(),
        createdAtMs: Date.now(),
        available: true,
      });
      return { soundId, measuredLufs: -21.4, appliedGainDb: 5.4 };
    },
    scoped_update_space_sound(args) {
      assertName(args.name);
      Object.assign(find(args.spaceId, args.soundId), { name: args.name, emoji: args.emoji });
      return null;
    },
    scoped_remove_space_sound(args) {
      find(args.spaceId, args.soundId);
      packs.set(args.spaceId, packOf(args.spaceId).filter((entry) => entry.soundId !== args.soundId));
      return null;
    },
    scoped_fetch_space_sound(args) {
      find(args.spaceId, args.soundId).available = true;
      return null;
    },
    // "My sounds" per Space: allowed unless the Space turned them off.
    scoped_space_personal_sounds({ spaceId: id }) {
      context.memberSpace(id);
      return personalAllowed.get(id) ?? true;
    },
    scoped_set_space_personal_sounds({ spaceId: id, allowed }) {
      context.memberSpace(id);
      if (typeof allowed !== "boolean") refuse("scoped_invalid_input");
      personalAllowed.set(id, allowed);
      return null;
    },
    personal_sounds: () => personal.map((entry) => ({ ...entry })),
    add_personal_sound(args) {
      if (personal.length >= 128) refuse("personal_library_full");
      assertName(args.name);
      const durationMs = args.trimEndMs - args.trimStartMs;
      if (durationMs < 100 || durationMs > 8_000) refuse("sound_clip_too_long");
      const entry = {
        clipHash: context.nextId("personal"),
        name: args.name,
        emoji: args.emoji,
        durationMs,
        bytes: Math.round(durationMs * 6.2),
        addedAtMs: Date.now(),
        available: true,
      };
      personal = [...personal, entry];
      return { ...entry };
    },
    update_personal_sound(args) {
      assertName(args.name);
      personal = personal.map((entry) => entry.clipHash === args.clipHash ? { ...entry, name: args.name, emoji: args.emoji } : entry);
      return null;
    },
    remove_personal_sound(args) {
      personal = personal.filter((entry) => entry.clipHash !== args.clipHash);
      return null;
    },
    fetch_personal_sound(args) {
      personal = personal.map((entry) => entry.clipHash === args.clipHash ? { ...entry, available: true } : entry);
      return null;
    },
    soundboard_play({ sound: ref }) {
      shipped(ref);
      const own = ref.kind === "personal" ? personal.find((entry) => entry.clipHash === ref.clipHash) : null;
      context.emit(SOUNDBOARD_PLAYED_EVENT, {
        senderAccountId: context.localAccountId(),
        sound: ref,
        personal: own ? { name: own.name, emoji: own.emoji, durationMs: own.durationMs } : null,
        local: true,
        muted: false,
        pending: false,
      });
      return null;
    },
    soundboard_preview({ sound: ref }) {
      shipped(ref);
      return { durationMs: 1_000 };
    },
    soundboard_preview_source: (args) => ({ durationMs: args.trimEndMs - args.trimStartMs }),
    soundboard_stop_preview: () => null,
    soundboard_settings: () => structuredClone(settings),
    soundboard_set_settings(args) {
      settings = structuredClone(args.settings);
      return structuredClone(settings);
    },
    soundboard_favourites: () => structuredClone(favourites),
    soundboard_set_favourites(args) {
      favourites = structuredClone(args.favourites);
      return structuredClone(favourites);
    },
  };
}
