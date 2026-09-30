import { describe, expect, it } from "vitest";

import { EMOJI } from "./emojiData";
import {
  EMOJI_COLUMNS,
  EMOJI_RECENT_KEY,
  EMOJI_RECENT_MAX,
  emojiName,
  moveEmojiFocus,
  pushRecentEmoji,
  readRecentEmoji,
  recentEmojiEntries,
  searchEmoji,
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
});

describe("moving through the grid", () => {
  const columns = 4;
  // Two sections: 6 recent emoji (rows of 4 and 2) and 10 in the set (rows of 4, 4 and 2).
  const sizes = [6, 10];
  const at = (section: number, index: number) => ({ kind: "cell", cell: { section, index } });

  it("goes cell by cell with Left and Right, across the end of a section into the next", () => {
    expect(moveEmojiFocus(sizes, columns, { section: 0, index: 1 }, "ArrowRight")).toEqual(at(0, 2));
    expect(moveEmojiFocus(sizes, columns, { section: 0, index: 5 }, "ArrowRight")).toEqual(at(1, 0));
    expect(moveEmojiFocus(sizes, columns, { section: 1, index: 0 }, "ArrowLeft")).toEqual(at(0, 5));
    expect(moveEmojiFocus(sizes, columns, { section: 1, index: 9 }, "ArrowRight")).toBeNull();
    expect(moveEmojiFocus(sizes, columns, { section: 0, index: 0 }, "ArrowLeft")).toBeNull();
  });

  it("keeps the column with Up and Down", () => {
    expect(moveEmojiFocus(sizes, columns, { section: 1, index: 1 }, "ArrowDown")).toEqual(at(1, 5));
    expect(moveEmojiFocus(sizes, columns, { section: 1, index: 5 }, "ArrowUp")).toEqual(at(1, 1));
  });

  it("goes into the next section at its near row, a shorter row taking its last cell", () => {
    expect(moveEmojiFocus(sizes, columns, { section: 0, index: 2 }, "ArrowDown")).toEqual(at(0, 5));
    expect(moveEmojiFocus(sizes, columns, { section: 0, index: 5 }, "ArrowDown")).toEqual(at(1, 1));
    expect(moveEmojiFocus(sizes, columns, { section: 1, index: 3 }, "ArrowUp")).toEqual(at(0, 5));
    // Up from the first row of the set lands on the last row of the recents, in the same column.
    expect(moveEmojiFocus([6, 10], columns, { section: 1, index: 1 }, "ArrowUp")).toEqual(at(0, 5));
    expect(moveEmojiFocus([5, 10], columns, { section: 1, index: 3 }, "ArrowUp")).toEqual(at(0, 4));
  });

  it("lands on the last cell going down from a row above a shorter last row, and stays on the last row", () => {
    expect(moveEmojiFocus(sizes, columns, { section: 1, index: 7 }, "ArrowDown")).toEqual(at(1, 9));
    expect(moveEmojiFocus(sizes, columns, { section: 1, index: 9 }, "ArrowDown")).toBeNull();
    expect(moveEmojiFocus(sizes, columns, { section: 1, index: 8 }, "ArrowDown")).toBeNull();
  });

  it("goes back to the search field from the first row", () => {
    expect(moveEmojiFocus(sizes, columns, { section: 0, index: 2 }, "ArrowUp")).toEqual({ kind: "search" });
    expect(moveEmojiFocus([0, 10], columns, { section: 1, index: 3 }, "ArrowUp")).toEqual({ kind: "search" });
  });

  it("skips an empty section, and goes to the first and last cell with Home and End", () => {
    expect(moveEmojiFocus([0, 10], columns, { section: 1, index: 5 }, "Home")).toEqual(at(1, 0));
    expect(moveEmojiFocus([3, 0, 5], columns, { section: 0, index: 2 }, "ArrowRight")).toEqual(at(2, 0));
    expect(moveEmojiFocus([3, 0, 5], columns, { section: 2, index: 0 }, "ArrowLeft")).toEqual(at(0, 2));
    expect(moveEmojiFocus([3, 0, 5], columns, { section: 0, index: 0 }, "End")).toEqual(at(2, 4));
    expect(moveEmojiFocus([0, 0], columns, { section: 0, index: 0 }, "Home")).toBeNull();
  });

  it("ignores any other key", () => {
    expect(moveEmojiFocus(sizes, columns, { section: 0, index: 0 }, "a")).toBeNull();
    expect(moveEmojiFocus(sizes, columns, { section: 0, index: 0 }, "Enter")).toBeNull();
    expect(EMOJI_COLUMNS).toBe(8);
  });
});
