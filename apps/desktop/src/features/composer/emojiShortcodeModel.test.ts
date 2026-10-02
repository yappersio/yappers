import { describe, expect, it } from "vitest";

import { EMOJI } from "./emojiData";
import { applyEmojiShortcode, EMOJI_SUGGESTION_MAX, emojiShortcodeMatches,
  findEmojiShortcodeToken, matchingEmojiShortcode, replaceCompletedEmoji } from "./emojiShortcodeModel";

const JOY = "\u{1F602}";
const LAUGHING = "\u{1F606}";
const THUMBS_UP = "\u{1F44D}";
const read = (value: string) => findEmojiShortcodeToken(value, value.length);
const replace = (value: string) => replaceCompletedEmoji(value, value.length);

describe("the existing emoji shortcode set", () => {
  it("keeps all 304 emoji and gives each a unique conventional shortcode and unambiguous aliases", () => {
    expect(EMOJI).toHaveLength(304);
    const known = new Set<string>();
    for (const entry of EMOJI) {
      for (const code of [entry.shortcode, ...entry.aliases]) {
        expect(code, entry.en).toMatch(/^[a-z0-9_+-]+$/u);
        expect(known.has(code), code).toBe(false);
        known.add(code);
        expect(replace(`:${code}:`)?.value, code).toBe(entry.char);
      }
    }
  });

  it("uses familiar shortcodes rather than deriving descriptive Unicode names", () => {
    expect(replace(":laughing:")?.value).toBe(LAUGHING);
    expect(replace(":satisfied:")?.value).toBe(LAUGHING);
    expect(replace(":joy:")?.value).toBe(JOY);
    expect(replace(":+1:")?.value).toBe(THUMBS_UP);
    expect(replace(":thumbsup:")?.value).toBe(THUMBS_UP);
    expect(replace(":heart:")?.value).toBe("\u2764\ufe0f");
    expect(replace(":tada:")?.value).toBe("\u{1F389}");
    expect(replace(":computer:")?.value).toBe("\u{1F4BB}");
    expect(replace(":face_with_tears_of_joy:")).toBeNull();
  });
});

describe("the emoji token being typed", () => {
  it("starts after a colon and two letters at the beginning of a word", () => {
    expect(read(":")).toBeNull();
    expect(read(":l")).toBeNull();
    expect(read(":la")).toEqual({ start: 0, end: 3, query: "la", closed: false });
    expect(read("hello :la")?.start).toBe(6);
    expect(read("line one\n:la")?.start).toBe(9);
    expect(read("(:la")?.start).toBe(1);
    expect(read("Nice!:la")?.start).toBe(5);
    expect(read("Nice.:la")?.start).toBe(5);
    expect(read("Nice;:la")?.start).toBe(5);
    expect(read(":g\u00fcl")?.query).toBe("g\u00fcl");
    expect(read(":+1")).toBeNull();
  });

  it("does not trigger in times, words, escaped colons, URL paths or queries", () => {
    for (const value of ["12:30", "word:la", "\\:la", "https://example.test/:la",
      "https://example.test?q=(:la", "www.example.test/(:la", "<https://example.test/:la>",
      "mailto:la", "scheme://:la", "::la"]) {
      expect(read(value), value).toBeNull();
    }
  });

  it("does not trigger inside inline, unfinished or fenced code", () => {
    for (const value of ["`:la", "`code :la", "``code ` :la", "```\n:la",
      "```ts\nconst sample = :la"]) {
      expect(read(value), value).toBeNull();
    }
    expect(read("`code` :la")?.query).toBe("la");
    expect(read("```\ncode\n```\n:la")?.query).toBe("la");
    expect(read("\\`text :la")?.query).toBe("la");
  });

  it("uses the caret and consumes the rest of that shortcode without touching later words", () => {
    const value = "look :laughing: later";
    expect(findEmojiShortcodeToken(value, 8)).toEqual({ start: 5, end: 15, query: "la", closed: false });
    expect(findEmojiShortcodeToken(value, -1)).toBeNull();
    expect(findEmojiShortcodeToken(value, value.length + 1)).toBeNull();
    expect(read(`:${"a".repeat(257)}`)).toBeNull();
  });
});

describe("emoji suggestion ranking", () => {
  it("offers at most eight, with shortcode prefixes before name and word matches", () => {
    const matches = emojiShortcodeMatches("la");
    expect(matches.length).toBeLessThanOrEqual(EMOJI_SUGGESTION_MAX);
    expect(matches[0]?.shortcode).toBe("laughing");
    let lastPrefix = -1;
    matches.forEach((entry, index) => {
      if ([entry.shortcode, ...entry.aliases].some((code) => code.startsWith("la"))) lastPrefix = index;
    });
    for (const entry of matches.slice(lastPrefix + 1)) {
      expect([entry.shortcode, ...entry.aliases].some((code) => code.startsWith("la"))).toBe(false);
    }
    expect(emojiShortcodeMatches("l")).toEqual([]);
    expect(emojiShortcodeMatches("does_not_exist")).toEqual([]);
  });

  it("finds both English and Turkish names and words, folding accents and dotless i", () => {
    expect(emojiShortcodeMatches("kalp").map((entry) => entry.char)).toContain("\u2764\ufe0f");
    expect(emojiShortcodeMatches("heart").map((entry) => entry.char)).toContain("\u2764\ufe0f");
    expect(emojiShortcodeMatches("gul").some((entry) => entry.tr.includes("g\u00fcl"))).toBe(true);
    expect(emojiShortcodeMatches("s\u0131r").length).toBeGreaterThan(0);
    expect(emojiShortcodeMatches("komik").map((entry) => entry.char)).toContain(JOY);
  });

  it("puts recent matches first within each rank while preserving shortcode prefix priority", () => {
    const computer = EMOJI.find((entry) => entry.shortcode === "computer")!;
    expect(emojiShortcodeMatches("la", [JOY, computer.char])[0]?.char).toBe(computer.char);
    const prefix = emojiShortcodeMatches("la", [JOY]);
    expect(prefix[0]?.char).toBe(LAUGHING);
    expect(prefix.findIndex((entry) => entry.char === JOY)).toBeGreaterThan(0);
    const blue = EMOJI.find((entry) => entry.shortcode === "blue_heart")!;
    expect(emojiShortcodeMatches("kalp", [blue.char])[0]?.char).toBe(blue.char);
  });

  it("shows the conventional alias the writer is typing", () => {
    const thumb = EMOJI.find((entry) => entry.char === THUMBS_UP)!;
    expect(matchingEmojiShortcode(thumb, "thu")).toBe("thumbsup");
    expect(matchingEmojiShortcode(thumb, "yes")).toBe("+1");
  });
});

describe("shortcode replacement", () => {
  it("replaces an exact closing colon immediately, including symbolic and one-character codes", () => {
    expect(replace(":joy:")?.value).toBe(JOY);
    expect(replace(":+1:")?.value).toBe(THUMBS_UP);
    expect(replace(":-1:")?.value).toBe("\u{1F44E}");
    expect(replace(":v:")?.value).toBe("\u270c\ufe0f");
    expect(replace(":100:")?.value).toBe("\u{1F4AF}");
    expect(replace(":unknown:")).toBeNull();
    expect(replace(":jo")).toBeNull();
  });

  it("preserves following text and positions the caret after the complete emoji", () => {
    const value = "nice :joy: later";
    const result = replaceCompletedEmoji(value, 10);
    expect(result).toMatchObject({ value: `nice ${JOY} later`, caret: 7 });
    const token = findEmojiShortcodeToken("a :laughing: b", 5)!;
    const laughing = EMOJI.find((entry) => entry.char === LAUGHING)!;
    expect(applyEmojiShortcode("a :laughing: b", token, laughing))
      .toMatchObject({ value: `a ${LAUGHING} b`, caret: 4 });
  });

  it("does not use the old input caret to convert another shortcode during a pending programmatic edit", () => {
    const displayed = ":joy::v:";
    const typed = replaceCompletedEmoji(displayed, 5, displayed)!;
    expect(typed).toMatchObject({ value: `${JOY}:v:`, caret: 2 });
    // useDraftEditor reports its pending value while the DOM still holds the typed input and caret.
    expect(replaceCompletedEmoji(typed.value, 5, displayed)).toBeNull();
    expect(replaceCompletedEmoji(":v:", 3, ":v:")?.value).toBe("\u270c\ufe0f");
  });

  it("does not replace code, links, times or non-exact bilingual search words", () => {
    for (const value of ["` :joy:", "```\n:joy:", "https://example.test/(:joy:",
      "12:30:", ":kalp:", ":g\u00fcl:"]) expect(replace(value), value).toBeNull();
  });
});
