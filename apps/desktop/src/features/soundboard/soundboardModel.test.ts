import { describe, expect, it } from "vitest";

import type { DefaultSound, SoundRef, SpaceSound } from "../../bridge/soundboardBridge";
import { DEFAULT_SOUND_PACK, defaultSoundEntry } from "./defaultPack";
import {
  defaultTiles,
  favouriteTiles,
  filterSoundTiles,
  secondsLeft,
  soundboardTabs,
  soundGridMove,
  soundRefKey,
  soundTileState,
  spaceTiles,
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

  it("credits only Creative Commons 0 uploads or our own work", () => {
    const own = DEFAULT_SOUND_PACK.filter((entry) => entry.credit.kind !== "freesound").map((entry) => entry.key);
    expect(own).toEqual(["sadTrombone", "recordScratch", "bonk", "wow", "laughTrack", "drumroll"]);
  });
});

describe("soundboardTabs", () => {
  it("offers a direct call the default pack and the favourites only", () => {
    expect(soundboardTabs({ kind: "dm" })).toEqual(["default", "favourites"]);
    expect(soundboardTabs({ kind: "space", spaceId: HERE })).toEqual(["space", "default", "favourites"]);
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
