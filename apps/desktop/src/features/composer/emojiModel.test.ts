import { describe, expect, it } from "vitest";

import { EMOJI } from "./emojiData";
import {
  DEFAULT_EMOJI_RECENTS,
  EMOJI_RECENT_KEY,
  EMOJI_RECENT_MAX,
  emojiName,
  pushRecentEmoji,
  readRecentEmoji,
  recentEmojiEntries,
  recordRecentEmoji,
  searchEmoji,
  withDefaultRecents,
  writeRecentEmoji,
  type RecentStorage,
} from "./emojiModel";

const HEART = "\u2764\ufe0f";
const THUMBS_UP = "\u{1F44D}";
const FIRE = "\u{1F525}";

describe("the emoji set", () => {
  it("is about three hundred emoji, each named in both languages, none twice", () => {
    expect(EMOJI.length).toBeGreaterThanOrEqual(280);
    expect(EMOJI.length).toBeLessThanOrEqual(340);
    expect(new Set(EMOJI.map((entry) => entry.char)).size).toBe(EMOJI.length);
    for (const entry of EMOJI) {
      expect(entry.char.length, entry.en).toBeGreaterThan(0);
      expect(entry.en.trim(), entry.char).not.toBe("");
      expect(entry.tr.trim(), entry.en).not.toBe("");
      expect(entry.words, entry.en).toBe(entry.words.toLowerCase());
    }
  });

  it("names an emoji in the reader's language", () => {
    const heart = EMOJI.find((entry) => entry.char === HEART);
    if (heart === undefined) throw new Error("expected the red heart");
    expect(emojiName(heart, "en")).toBe("red heart");
    expect(emojiName(heart, "tr")).toBe("k\u0131rm\u0131z\u0131 kalp");
  });

  it("writes a symbol that shows as text with the variation selector, so it shows as a picture", () => {
    const textDefault = ["\u2764", "\u2600", "\u2744", "\u2699", "\u2709", "\u2702", "\u2714", "\u27a1", "\u26a0"];
    for (const symbol of textDefault) {
      const entry = EMOJI.find((known) => known.char.startsWith(symbol));
      expect(entry?.char, symbol).toBe(`${symbol}\ufe0f`);
    }
  });
});

describe("searching the emoji", () => {
  const found = (query: string) => searchEmoji(query).map((entry) => entry.en);

  it("finds the whole set for an empty query", () => {
    expect(searchEmoji("")).toHaveLength(EMOJI.length);
    expect(searchEmoji("   ")).toHaveLength(EMOJI.length);
  });

  it("finds by an English name or a Turkish name, whatever the language of the app", () => {
    expect(found("heart")).toContain("red heart");
    expect(found("kalp")).toContain("red heart");
    expect(found("k\u0131rm\u0131z\u0131 kalp")).toContain("red heart");
    expect(found("thumbs")).toEqual(expect.arrayContaining(["thumbs up", "thumbs down"]));
  });

  it("folds case, accents and the Turkish dotless i", () => {
    expect(found("KALP")).toContain("red heart");
    expect(found("ates")).toContain("fire");
    expect(found("\u00c7\u0130LEK")).toContain("strawberry");
    expect(found("gulumseyen")).toContain("smiling face with halo");
    expect(found("dus")).toContain("thinking face");
  });

  it("wants every word of the query to begin a word of the emoji", () => {
    expect(found("grin fa")).toContain("grinning face");
    expect(found("grin sweat")).toEqual(["grinning face with sweat"]);
    expect(found("grin xyz")).toEqual([]);
    expect(found("nothing like this")).toEqual([]);
  });

  it("finds by the extra words too", () => {
    expect(found("lol")).toEqual(expect.arrayContaining(["face with tears of joy", "rolling on the floor laughing"]));
    expect(found("aski")).toEqual([]);
    expect(found("ask")).toContain("smiling face with hearts");
  });

  it("puts an emoji one of whose names begins with the query before those that only hold the word", () => {
    const results = found("fire");
    expect(results[0]).toBe("fire");
    expect(results).toContain("fire engine");
    expect(found("star")[0]).toBe("star");
  });
});

describe("the recent emoji", () => {
  it("puts the newest first, moves a repeat up, and keeps three rows", () => {
    expect(pushRecentEmoji([], HEART)).toEqual([HEART]);
    expect(pushRecentEmoji([HEART, FIRE], THUMBS_UP)).toEqual([THUMBS_UP, HEART, FIRE]);
    expect(pushRecentEmoji([THUMBS_UP, HEART, FIRE], FIRE)).toEqual([FIRE, THUMBS_UP, HEART]);
    const full = EMOJI.slice(0, EMOJI_RECENT_MAX).map((entry) => entry.char);
    const pushed = pushRecentEmoji(full, HEART);
    expect(pushed).toHaveLength(EMOJI_RECENT_MAX);
    expect(pushed[0]).toBe(HEART);
    expect(pushed).not.toContain(full[EMOJI_RECENT_MAX - 1]);
  });

  it("shows the ones the set still holds, in order", () => {
    expect(recentEmojiEntries([FIRE, "\u{1F9D9}", HEART]).map((entry) => entry.en)).toEqual(["fire", "red heart"]);
  });

  function storage(initial?: string): RecentStorage & { kept: () => string | null } {
    let value: string | null = initial ?? null;
    return {
      getItem: () => value,
      setItem: (_key, next) => {
        value = next;
      },
      kept: () => value,
    };
  }

  it("is kept on the device and read back", () => {
    const device = storage();
    writeRecentEmoji([FIRE, HEART], device);
    expect(device.kept()).toBe(JSON.stringify([FIRE, HEART]));
    expect(readRecentEmoji(device)).toEqual([FIRE, HEART]);
    expect(EMOJI_RECENT_KEY).toBe("hub.emoji.recent.v1");
  });

  it("reads nothing where the storage is missing, empty, blocked or holds something else", () => {
    expect(readRecentEmoji(null)).toEqual([]);
    expect(readRecentEmoji(storage())).toEqual([]);
    expect(readRecentEmoji(storage("not json"))).toEqual([]);
    expect(readRecentEmoji(storage('{"a":1}'))).toEqual([]);
    expect(readRecentEmoji(storage(JSON.stringify([1, null, FIRE, "", "x".repeat(40)])))).toEqual([FIRE]);
    const blocked: RecentStorage = {
      getItem: () => {
        throw new Error("blocked");
      },
      setItem: () => {
        throw new Error("blocked");
      },
    };
    expect(readRecentEmoji(blocked)).toEqual([]);
    expect(() => writeRecentEmoji([FIRE], blocked)).not.toThrow();
    expect(() => writeRecentEmoji([FIRE], null)).not.toThrow();
  });

  it("reads at most three rows, however many were kept", () => {
    const many = Array.from({ length: 40 }, (_, index) => String.fromCodePoint(0x1f600 + index));
    expect(readRecentEmoji(storage(JSON.stringify(many)))).toHaveLength(EMOJI_RECENT_MAX);
  });

  function shared(): RecentStorage {
    const values = new Map<string, string>();
    return { getItem: (key) => values.get(key) ?? null, setItem: (key, next) => void values.set(key, next) };
  }

  it("fills an empty Recent tab with the popular set, in order", () => {
    expect(withDefaultRecents([])).toEqual(["👍", "❤️", "😂", "😮", "😢", "🙏", "🔥", "🎉", "👀", "😊"]);
    expect(withDefaultRecents(readRecentEmoji(storage()))).toEqual([...DEFAULT_EMOJI_RECENTS]);
  });

  it("puts what was used first and tops up with the defaults not already there", () => {
    expect(withDefaultRecents([FIRE, "🦄"])).toEqual(["🔥", "🦄", "👍", "❤️", "😂", "😮", "😢", "🙏", "🎉", "👀"]);
    const ten = Array.from({ length: 10 }, (_, index) => String.fromCodePoint(0x1f600 + index));
    expect(withDefaultRecents(ten)).toEqual(ten);
  });

  it("records a use in storage and survives a remount (a fresh read)", () => {
    const device = shared();
    recordRecentEmoji(FIRE, device);
    recordRecentEmoji(HEART, device);
    expect(readRecentEmoji(device)).toEqual([HEART, FIRE]);
    expect(readRecentEmoji(device)).toEqual([HEART, FIRE]);
  });

  it("never lets a second picker instance overwrite a newer use with its older copy", () => {
    const device = shared();
    recordRecentEmoji(FIRE, device);
    const firstOpened = readRecentEmoji(device);
    const secondOpened = readRecentEmoji(device);
    recordRecentEmoji(HEART, device);
    // The second instance picks later, though it opened with the old list: each use is read fresh.
    recordRecentEmoji("🦄", device);
    expect(firstOpened).toEqual(secondOpened);
    expect(readRecentEmoji(device)).toEqual(["🦄", HEART, FIRE]);
  });
});
