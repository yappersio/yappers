import { describe, expect, it } from "vitest";

import type { DefaultSound, PersonalSound, SoundRef, SpaceSound } from "../../bridge/soundboardBridge";
import { DEFAULT_SOUND_PACK, defaultSoundEntry } from "./defaultPack";
import {
  defaultTiles,
  favouriteTiles,
  filterSoundTiles,
  PAD_COLUMNS,
  padSlots,
  personalSoundsAllowed,
  personalTiles,
  secondsLeft,
  soundboardTabs,
  soundGridMove,
  soundRefKey,
  soundTileState,
  spaceTiles,
  timedMark,
  toggledFavourites,
  type SoundTile,
} from "./soundboardModel";

const HERE = "1".repeat(64);
const ELSEWHERE = "2".repeat(64);
const SOUND = "3".repeat(64);
const GONE = "4".repeat(64);

const shipped: DefaultSound = { id: 1, key: "airhorn", emoji: "A", durationMs: 1_600, available: true };
const unshipped: DefaultSound = { id: 2, key: "rimshot", emoji: "R", durationMs: null, available: false };
const spaceSound: SpaceSound = {
  soundId: SOUND,
  name: "Victory",
  emoji: null,
  durationMs: 1_200,
  bytes: 1_000,
  uploaderAccountId: "5".repeat(64),
  createdAtMs: 0,
  available: false,
};
const idle = { fetching: new Set<string>(), playingKey: null, coolingDown: false };

describe("the default pack manifest", () => {
  it("names fourteen sounds with stable ids 1 to 14, each once", () => {
    expect(DEFAULT_SOUND_PACK.map((entry) => entry.id)).toEqual([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14]);
    expect(new Set(DEFAULT_SOUND_PACK.map((entry) => entry.key)).size).toBe(14);
    expect(defaultSoundEntry(1)?.key).toBe("airhorn");
    expect(defaultSoundEntry(15)).toBeNull();
  });

  it("lists every default sound once, with an emoji and no third-party credit", () => {
    for (const entry of DEFAULT_SOUND_PACK) {
      expect(entry.emoji.length).toBeGreaterThan(0);
      expect(Object.keys(entry).sort()).toEqual(["emoji", "id", "key"]);
    }
  });
});

describe("soundboardTabs", () => {
  it("offers a direct call the person's own sounds, the default pack and the favourites", () => {
    expect(soundboardTabs({ kind: "dm" })).toEqual(["personal", "default", "favourites"]);
    expect(soundboardTabs({ kind: "space", spaceId: HERE })).toEqual(["space", "personal", "default", "favourites"]);
  });
});

describe("soundTileState", () => {
  it("tells every state apart, the unreachable and unshipped first", () => {
    const [ready, comingSoon] = defaultTiles([shipped, unshipped], []);
    const [remote] = spaceTiles(HERE, [spaceSound], []);
    expect(soundTileState(ready!, idle)).toBe("ready");
    expect(soundTileState(comingSoon!, idle)).toBe("comingSoon");
    expect(soundTileState(remote!, idle)).toBe("remote");
    expect(soundTileState(remote!, { ...idle, fetching: new Set([remote!.key]) })).toBe("downloading");
    expect(soundTileState(ready!, { ...idle, playingKey: ready!.key })).toBe("playing");
    expect(soundTileState(ready!, { ...idle, coolingDown: true })).toBe("cooldown");
    expect(soundTileState({ ...ready!, reachable: false }, { ...idle, playingKey: ready!.key })).toBe("unavailable");
  });
});

describe("favouriteTiles", () => {
  const favourites: SoundRef[] = [
    { kind: "space", spaceId: HERE, soundId: SOUND },
    { kind: "default", id: 1 },
    { kind: "space", spaceId: ELSEWHERE, soundId: SOUND },
    { kind: "space", spaceId: HERE, soundId: GONE },
  ];

  it("keeps a direct call to default favourites", () => {
    const tiles = favouriteTiles({ kind: "dm" }, favourites, [shipped], { [HERE]: [spaceSound] });
    expect(tiles.map((tile) => tile.key)).toEqual(["default:1"]);
  });

  it("shows another Space's favourite disabled, drops one gone from its pack", () => {
    const tiles = favouriteTiles({ kind: "space", spaceId: HERE }, favourites, [shipped], { [HERE]: [spaceSound] });
    expect(tiles.map((tile) => [tile.key, tile.reachable])).toEqual([
      [soundRefKey(favourites[0]!), true],
      ["default:1", true],
      [soundRefKey(favourites[2]!), false],
    ]);
    expect(tiles.every((tile) => tile.favourite)).toBe(true);
  });
});

describe("toggledFavourites", () => {
  it("appends a new favourite and removes a starred one", () => {
    const one: SoundRef = { kind: "default", id: 1 };
    const two: SoundRef = { kind: "space", spaceId: HERE, soundId: SOUND };
    expect(toggledFavourites([one], two)).toEqual([one, two]);
    expect(toggledFavourites([one, two], { kind: "default", id: 1 })).toEqual([two]);
  });
});

describe("filterSoundTiles", () => {
  it("matches the shown name, ignoring case by the locale's rules", () => {
    const tiles: SoundTile[] = spaceTiles(HERE, [{ ...spaceSound, name: "IRMAK" }, { ...spaceSound, soundId: GONE, name: "Ding" }], []);
    const name = (tile: SoundTile) => tile.userName ?? "";
    expect(filterSoundTiles(tiles, "\u0131rm", name, "tr").map((tile) => tile.userName)).toEqual(["IRMAK"]);
    expect(filterSoundTiles(tiles, "  ", name, "en")).toHaveLength(2);
  });
});

describe("soundGridMove", () => {
  it("moves by one and by a row, stopping at the edges", () => {
    expect(soundGridMove(0, "ArrowLeft", 10, 4)).toBe(0);
    expect(soundGridMove(3, "ArrowRight", 10, 4)).toBe(4);
    expect(soundGridMove(9, "ArrowRight", 10, 4)).toBe(9);
    expect(soundGridMove(5, "ArrowDown", 10, 4)).toBe(9);
    expect(soundGridMove(7, "ArrowDown", 10, 4)).toBe(7);
    expect(soundGridMove(5, "ArrowUp", 10, 4)).toBe(1);
    expect(soundGridMove(2, "ArrowUp", 10, 4)).toBe(2);
    expect(soundGridMove(5, "Home", 10, 4)).toBe(0);
    expect(soundGridMove(5, "End", 10, 4)).toBe(9);
    expect(soundGridMove(5, "Enter", 10, 4)).toBeNull();
  });
});

describe("secondsLeft", () => {
  it("rounds up while the wait runs and stops at zero", () => {
    expect(secondsLeft(2_100, 0)).toBe(3);
    expect(secondsLeft(1_000, 1_000)).toBe(0);
  });
});

describe("padSlots", () => {
  const tiles = (count: number): SoundTile[] =>
    Array.from({ length: count }, (_, index) => ({ ...defaultTiles([shipped], [])[0]!, key: `t${index}` }));

  it("fills the last row with blank pads so the bank stays a rectangle", () => {
    const slots = padSlots(tiles(14), PAD_COLUMNS);
    expect(slots).toHaveLength(16);
    expect(slots.slice(14).map((slot) => slot.kind)).toEqual(["blank", "blank"]);
  });

  it("adds no pads to a whole row", () => {
    expect(padSlots(tiles(8), 4)).toHaveLength(8);
    expect(padSlots([], 4)).toEqual([]);
  });

  it("fills a manager's bank to its minimum with add pads first, then blanks", () => {
    const slots = padSlots(tiles(3), 4, { minPads: 16, addable: 2 });
    expect(slots).toHaveLength(16);
    expect(slots.slice(0, 3).every((slot) => slot.kind === "sound")).toBe(true);
    expect(slots.slice(3, 5).map((slot) => slot.kind)).toEqual(["add", "add"]);
    expect(slots.slice(5).every((slot) => slot.kind === "blank")).toBe(true);
  });

  it("makes every empty pad an add pad while the pack has room", () => {
    const slots = padSlots([], 4, { minPads: 16, addable: 48 });
    expect(slots).toHaveLength(16);
    expect(slots.every((slot) => slot.kind === "add")).toBe(true);
  });

  it("keeps the keys unique and the sound pads in order", () => {
    const slots = padSlots(tiles(5), 4, { minPads: 12, addable: 3 });
    expect(new Set(slots.map((slot) => slot.key)).size).toBe(slots.length);
    expect(slots.filter((slot) => slot.kind === "sound").map((slot) => slot.key)).toEqual(["t0", "t1", "t2", "t3", "t4"]);
  });
});

describe("timedMark", () => {
  it("measures the part of a mark already past", () => {
    expect(timedMark({ fromMs: 1_000, untilMs: 3_000 }, 1_500)).toEqual({ lengthMs: 2_000, pastMs: 500 });
  });

  it("ends with the mark and ignores a mark with no length", () => {
    expect(timedMark({ fromMs: 1_000, untilMs: 3_000 }, 3_000)).toBeNull();
    expect(timedMark({ fromMs: 3_000, untilMs: 3_000 }, 1_000)).toBeNull();
    expect(timedMark(null, 0)).toBeNull();
  });

  it("clamps a clock that reads before the start", () => {
    expect(timedMark({ fromMs: 1_000, untilMs: 3_000 }, 900)).toEqual({ lengthMs: 2_000, pastMs: 0 });
  });
});

describe("My sounds", () => {
  const OWNER = "5".repeat(64);
  const mine: PersonalSound = {
    clipHash: "6".repeat(64), name: "Mine", emoji: null, durationMs: 900, bytes: 9_000, addedAtMs: 1, available: false,
  };
  const library = { ownerAccountId: OWNER, sounds: [mine], allowed: true };
  const ref: SoundRef = { kind: "personal", ownerAccountId: OWNER, clipHash: mine.clipHash };

  it("keys a personal sound by its owner and clip", () => {
    expect(soundRefKey(ref)).toBe(`personal:${OWNER}:${mine.clipHash}`);
  });

  it("shows the library's sounds by name, remote until the clip is here", () => {
    const [tile] = personalTiles(library, [ref]);
    expect(tile!.userName).toBe("Mine");
    expect(tile!.favourite).toBe(true);
    expect(soundTileState(tile!, idle)).toBe("remote");
    expect(soundTileState(personalTiles({ ...library, sounds: [{ ...mine, available: true }] }, [])[0]!, idle)).toBe("ready");
  });

  it("shows the library unavailable where the Space turned personal sounds off", () => {
    expect(soundTileState(personalTiles({ ...library, allowed: false }, [])[0]!, idle)).toBe("unavailable");
  });

  it("allows personal sounds in a direct call and in a Space unless it turned them off", () => {
    const here = { kind: "space", spaceId: HERE } as const;
    expect(personalSoundsAllowed({ kind: "dm" }, { [HERE]: false })).toBe(true);
    expect(personalSoundsAllowed(here, {})).toBe(true);
    expect(personalSoundsAllowed(here, { [ELSEWHERE]: false })).toBe(true);
    expect(personalSoundsAllowed(here, { [HERE]: true })).toBe(true);
    expect(personalSoundsAllowed(here, { [HERE]: false })).toBe(false);
  });

  it("resolves a starred personal sound of this account only, in any call", () => {
    expect(favouriteTiles({ kind: "dm" }, [ref], [], {}, library)).toHaveLength(1);
    expect(favouriteTiles({ kind: "space", spaceId: HERE }, [ref], [], {}, library)).toHaveLength(1);
    expect(favouriteTiles({ kind: "dm" }, [ref], [], {}, { ...library, ownerAccountId: "7".repeat(64) })).toEqual([]);
    expect(favouriteTiles({ kind: "dm" }, [ref], [], {}, { ...library, sounds: [] })).toEqual([]);
    expect(favouriteTiles({ kind: "dm" }, [ref], [], {})).toEqual([]);
  });
});
