import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  addPersonalSound,
  listenForSoundboardPlayed,
  parsePersonalClipEvent,
  parseSoundboardPlayed,
  parseSoundboardSettings,
  scopedAddSpaceSound,
  scopedFetchSpaceSound,
  scopedRemoveSpaceSound,
  scopedSetSpacePersonalSounds,
  scopedSpacePersonalSounds,
  scopedSpaceSounds,
  scopedUpdateSpaceSound,
  SOUNDBOARD_PLAYED_EVENT,
  soundboardDefaultPack,
  soundboardFavourites,
  soundboardPlay,
  soundboardPreview,
  soundboardStopPreview,
  soundboardPreviewSource,
  soundboardSetFavourites,
  soundboardSetSettings,
} from "./soundboardBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

const SPACE = "1".repeat(64);
const SOUND = "2".repeat(64);
const ACCOUNT = "3".repeat(64);

const spaceSound = {
  soundId: SOUND,
  name: "Victory",
  emoji: null,
  durationMs: 1_200,
  bytes: 40_000,
  uploaderAccountId: ACCOUNT,
  createdAtMs: 1_700_000_000_000,
  available: true,
};
const defaultSound = { id: 1, key: "airhorn", emoji: "\u{1F4EF}", durationMs: null, available: false };
const settings = { muted: false, gainPercent: 100, peers: { [ACCOUNT]: { muted: true, gainPercent: 40 } } };
const played = {
  senderAccountId: ACCOUNT,
  sound: { kind: "space", spaceId: SPACE, soundId: SOUND },
  personal: null,
  local: false,
  muted: true,
  pending: false,
};
const CLIP = "c".repeat(64);
const personalPlayed = {
  senderAccountId: ACCOUNT,
  sound: { kind: "personal", ownerAccountId: ACCOUNT, clipHash: CLIP },
  personal: { name: "Mine", emoji: null, durationMs: 900 },
  local: false,
  muted: false,
  pending: true,
};

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(listen).mockReset();
});

describe("soundboard packs", () => {
  it("reads the default pack and a Space's pack exactly as the host writes them", async () => {
    vi.mocked(invoke).mockResolvedValue([defaultSound, { ...defaultSound, id: 2, durationMs: 900, available: true }]);
    await expect(soundboardDefaultPack()).resolves.toHaveLength(2);
    expect(invoke).toHaveBeenCalledWith("soundboard_default_pack");
    vi.mocked(invoke).mockResolvedValue([spaceSound]);
    await expect(scopedSpaceSounds(SPACE)).resolves.toEqual([spaceSound]);
    expect(invoke).toHaveBeenLastCalledWith("scoped_space_sounds", { spaceId: SPACE });
  });

  it("refuses a malformed pack", async () => {
    for (const bad of [
      [{ ...defaultSound, available: true }],
      [defaultSound, defaultSound],
      [{ ...defaultSound, id: 0 }],
      [{ ...defaultSound, extra: 1 }],
    ]) {
      vi.mocked(invoke).mockResolvedValue(bad);
      await expect(soundboardDefaultPack()).rejects.toThrow();
    }
    for (const bad of [
      [{ ...spaceSound, durationMs: 8_001 }],
      [{ ...spaceSound, durationMs: 99 }],
      [{ ...spaceSound, name: "" }],
      [{ ...spaceSound, soundId: "abc" }],
      Array.from({ length: 49 }, () => spaceSound),
    ]) {
      vi.mocked(invoke).mockResolvedValue(bad);
      await expect(scopedSpaceSounds(SPACE)).rejects.toThrow();
    }
  });
});

describe("Space sound management", () => {
  it("sends an upload with its trim and reads the result", async () => {
    vi.mocked(invoke).mockResolvedValue({ soundId: SOUND, measuredLufs: -21.5, appliedGainDb: 5.5 });
    const upload = { spaceId: SPACE, name: "Victory", emoji: null, sourceBase64: "AAAA", trimStartMs: 0, trimEndMs: 5_000 };
    await expect(scopedAddSpaceSound(upload)).resolves.toEqual({ soundId: SOUND, measuredLufs: -21.5, appliedGainDb: 5.5 });
    expect(invoke).toHaveBeenCalledWith("scoped_add_space_sound", upload);
  });

  it("refuses a bad name, emoji or trim before invoking", async () => {
    const upload = { spaceId: SPACE, name: "Victory", emoji: null, sourceBase64: "AAAA", trimStartMs: 0, trimEndMs: 1_000 };
    await expect(scopedAddSpaceSound({ ...upload, name: " " })).rejects.toThrow("name is invalid");
    await expect(scopedAddSpaceSound({ ...upload, name: "x".repeat(33) })).rejects.toThrow("name is invalid");
    await expect(scopedAddSpaceSound({ ...upload, emoji: "" })).rejects.toThrow("emoji is invalid");
    await expect(scopedAddSpaceSound({ ...upload, trimEndMs: 50 })).rejects.toThrow("trimEndMs is invalid");
    await expect(scopedAddSpaceSound({ ...upload, trimEndMs: 8_001 })).rejects.toThrow("trimEndMs is invalid");
    await expect(addPersonalSound({ name: "Mine", emoji: null, sourceBase64: "AAAA", trimStartMs: 0, trimEndMs: 8_001 }))
      .rejects.toThrow("trimEndMs is invalid");
    await expect(soundboardPreviewSource("AAAA", 2_000, 1_000)).rejects.toThrow("trimEndMs is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("updates, removes and fetches a sound by its ids", async () => {
    vi.mocked(invoke).mockResolvedValue(null);
    await scopedUpdateSpaceSound(SPACE, SOUND, "Win", "\u{1F3C6}");
    expect(invoke).toHaveBeenLastCalledWith("scoped_update_space_sound", { spaceId: SPACE, soundId: SOUND, name: "Win", emoji: "\u{1F3C6}" });
    await scopedRemoveSpaceSound(SPACE, SOUND);
    expect(invoke).toHaveBeenLastCalledWith("scoped_remove_space_sound", { spaceId: SPACE, soundId: SOUND });
    await scopedFetchSpaceSound(SPACE, SOUND);
    expect(invoke).toHaveBeenLastCalledWith("scoped_fetch_space_sound", { spaceId: SPACE, soundId: SOUND });
    vi.mocked(invoke).mockResolvedValue({ unexpected: true });
    await expect(scopedRemoveSpaceSound(SPACE, SOUND)).rejects.toThrow();
  });

  it("reads and sets whether members may play their own sounds in a Space", async () => {
    vi.mocked(invoke).mockResolvedValue(false);
    await expect(scopedSpacePersonalSounds(SPACE)).resolves.toBe(false);
    expect(invoke).toHaveBeenLastCalledWith("scoped_space_personal_sounds", { spaceId: SPACE });
    vi.mocked(invoke).mockResolvedValue(true);
    await expect(scopedSpacePersonalSounds(SPACE)).resolves.toBe(true);
    for (const bad of [null, undefined, "true", 1, { allowed: true }]) {
      vi.mocked(invoke).mockResolvedValue(bad);
      await expect(scopedSpacePersonalSounds(SPACE)).rejects.toThrow();
    }
    vi.mocked(invoke).mockResolvedValue(null);
    await scopedSetSpacePersonalSounds(SPACE, false);
    expect(invoke).toHaveBeenLastCalledWith("scoped_set_space_personal_sounds", { spaceId: SPACE, allowed: false });
    vi.mocked(invoke).mockResolvedValue({ unexpected: true });
    await expect(scopedSetSpacePersonalSounds(SPACE, true)).rejects.toThrow();
  });

  it("refuses a bad Space id or flag before invoking", async () => {
    await expect(scopedSpacePersonalSounds("abc")).rejects.toThrow();
    await expect(scopedSetSpacePersonalSounds("abc", true)).rejects.toThrow();
    await expect(scopedSetSpacePersonalSounds(SPACE, "yes" as never)).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("play and preview", () => {
  it("sends a sound reference copied down to its kind's keys", async () => {
    vi.mocked(invoke).mockResolvedValue(null);
    await soundboardPlay({ kind: "default", id: 3, extra: true } as never);
    expect(invoke).toHaveBeenLastCalledWith("soundboard_play", { sound: { kind: "default", id: 3 } });
    vi.mocked(invoke).mockResolvedValue({ durationMs: 1_200 });
    await expect(soundboardPreview({ kind: "space", spaceId: SPACE, soundId: SOUND })).resolves.toEqual({ durationMs: 1_200 });
    expect(invoke).toHaveBeenLastCalledWith("soundboard_preview", { sound: { kind: "space", spaceId: SPACE, soundId: SOUND } });
    vi.mocked(invoke).mockResolvedValue(null);
    await expect(soundboardPlay({ kind: "space", spaceId: "bad", soundId: SOUND })).rejects.toThrow();
  });

  it("reads a preview's length and stops it", async () => {
    vi.mocked(invoke).mockResolvedValue({ durationMs: 99 });
    await expect(soundboardPreview({ kind: "default", id: 1 })).rejects.toThrow();
    vi.mocked(invoke).mockResolvedValue(null);
    await expect(soundboardPreview({ kind: "default", id: 1 })).rejects.toThrow();
    await soundboardStopPreview();
    expect(invoke).toHaveBeenLastCalledWith("soundboard_stop_preview");
  });
});

describe("settings and favourites", () => {
  it("reads and writes the settings", async () => {
    expect(parseSoundboardSettings(settings)).toEqual(settings);
    vi.mocked(invoke).mockResolvedValue(settings);
    await expect(soundboardSetSettings(settings)).resolves.toEqual(settings);
    expect(invoke).toHaveBeenCalledWith("soundboard_set_settings", { settings });
  });

  it("refuses settings out of range", () => {
    for (const bad of [
      { ...settings, gainPercent: 201 },
      { ...settings, gainPercent: 1.5 },
      { ...settings, peers: { short: { muted: false, gainPercent: 100 } } },
      { ...settings, peers: { [ACCOUNT]: { muted: false, gainPercent: -1 } } },
      { ...settings, extra: 1 },
    ]) {
      expect(() => parseSoundboardSettings(bad)).toThrow();
    }
  });

  it("reads and writes the favourites", async () => {
    const favourites = [{ kind: "default", id: 1 }, { kind: "space", spaceId: SPACE, soundId: SOUND }];
    vi.mocked(invoke).mockResolvedValue(favourites);
    await expect(soundboardFavourites()).resolves.toEqual(favourites);
    await expect(soundboardSetFavourites(favourites as never)).resolves.toEqual(favourites);
    expect(invoke).toHaveBeenLastCalledWith("soundboard_set_favourites", { favourites });
    vi.mocked(invoke).mockResolvedValue([{ kind: "space", spaceId: SPACE }]);
    await expect(soundboardFavourites()).rejects.toThrow();
  });
});

describe("the played event", () => {
  it("reads a well-formed event and refuses anything else", () => {
    expect(parseSoundboardPlayed(played)).toEqual(played);
    for (const bad of [
      null,
      { ...played, extra: 1 },
      { ...played, local: "yes" },
      { ...played, senderAccountId: "short" },
      { ...played, sound: { kind: "default", id: 0 } },
      { ...played, sound: { kind: "other" } },
    ]) {
      expect(() => parseSoundboardPlayed(bad)).toThrow();
    }
  });

  it("reads a personal sound's play with its name, and only with it", () => {
    expect(parseSoundboardPlayed(personalPlayed)).toEqual(personalPlayed);
    expect(() => parseSoundboardPlayed({ ...personalPlayed, personal: null })).toThrow();
    expect(() => parseSoundboardPlayed({ ...played, personal: personalPlayed.personal })).toThrow();
    expect(() => parseSoundboardPlayed({ ...personalPlayed, pending: "yes" })).toThrow();
    expect(() => parseSoundboardPlayed({ ...personalPlayed, sound: { kind: "personal", ownerAccountId: ACCOUNT, clipHash: "C".repeat(64) } })).toThrow();
  });

  it("reads a personal clip's outcome", () => {
    expect(parsePersonalClipEvent({ clipHash: CLIP, outcome: "unreachable" })).toEqual({ clipHash: CLIP, outcome: "unreachable" });
    expect(() => parsePersonalClipEvent({ clipHash: CLIP, outcome: "lost" })).toThrow();
    expect(() => parsePersonalClipEvent({ clipHash: CLIP, outcome: "fetched", extra: 1 })).toThrow();
  });

  it("hands on only well-formed events", async () => {
    let handler: ((event: { payload: unknown }) => void) | null = null;
    vi.mocked(listen).mockImplementation(async (_name, callback) => {
      handler = callback as never;
      return () => {};
    });
    const seen: unknown[] = [];
    await listenForSoundboardPlayed((event) => seen.push(event));
    expect(listen).toHaveBeenCalledWith(SOUNDBOARD_PLAYED_EVENT, expect.any(Function));
    handler!({ payload: { ...played, local: 1 } });
    handler!({ payload: played });
    expect(seen).toEqual([played]);
  });
});
