import { describe, expect, it, vi } from "vitest";

import { fold } from "../../app/notifications/mentions";
import { emojiComponentSwatch } from "../../shared/emoji/emojiGraphics";
import { buildEmojiGraphics, normalizedHexcode, renderEmojiSvg } from "../../../scripts/build-emoji-graphics.mjs";
import { emojiOnlyCount, isEmojiGlyph, normalizedEmojiHex, splitEmojiText } from "../../shared/emoji/emojiUnicode";
import { EMOJI } from "./emojiData";
import { createEmojiCatalogCache } from "./emojiCatalog";
import { buildEmojiCatalog } from "./emojiCatalogData";
import qualified from "./data/emojiQualification17.json";
import { getEmojiVariants, readRecentEmoji, recentEmojiEntries, searchEmoji, selectEmojiTone } from "./emojiModel";
import { emojiShortcodeMatches, replaceCompletedEmoji } from "./emojiShortcodeModel";

const catalog = buildEmojiCatalog();
const graphics = buildEmojiGraphics();

describe("the complete pinned Unicode 17 catalog", () => {
  it("contains exactly every official fully-qualified emoji and component with no extras", () => {
    expect(catalog.stats).toEqual({ fullyQualified: 3944, components: 9, total: 3953, maxUtf16: 15, maxUtf8: 35 });
    expect(catalog.entries).toHaveLength(1923);
    expect([...catalog.byHexcode.keys()].sort()).toEqual(Object.keys(qualified.glyphs).sort());
    for (const [hex, char] of Object.entries(qualified.glyphs)) {
      expect(catalog.byHexcode.get(hex)?.char, hex).toBe(char);
      expect(isEmojiGlyph(char, catalog), hex).toBe(true);
    }
  });

  it("has primary CLDR Turkish names and keywords for all 3953 categorized glyphs", () => {
    for (const entry of catalog.all) {
      expect(entry.en.length, entry.hexcode).toBeGreaterThan(0);
      expect(entry.tr.length, entry.hexcode).toBeGreaterThan(0);
    }
    const flag = catalog.byChar.get("\u{1F1F9}\u{1F1F7}")!;
    expect(flag.tr).toContain("T\u00fcrkiye");
    expect(searchEmoji("turkiye", catalog)).toContain(flag);
    expect(searchEmoji("kirpi", catalog).some((entry) => entry.tr.includes("kirpi"))).toBe(true);
    expect(catalog.categories).toHaveLength(10);
    expect(catalog.categories.every((category) => category.en && category.tr)).toBe(true);
  });

  it("uses a consistent padded key for hash, star and digit keycaps across qualification and Turkish lookup", () => {
    for (const [char, hex] of [["#\uFE0F\u20E3", "0023-20E3"], ["*\uFE0F\u20E3", "002A-20E3"], ["0\uFE0F\u20E3", "0030-20E3"]]) {
      expect(normalizedEmojiHex(char)).toBe(hex);
      expect(catalog.byHexcode.get(hex)?.char).toBe(char);
      expect(catalog.byHexcode.get(hex)?.tr).toBeTruthy();
      expect(graphics.has(hex)).toBe(true);
    }
  });

  it("preserves every historical shortcode and alias while using qualified Unicode output", () => {
    for (const old of EMOJI) for (const code of [old.shortcode, ...old.aliases]) {
      const expected = catalog.byHexcode.get(normalizedEmojiHex(old.char))!;
      expect(catalog.byShortcode.get(fold(code)), code).toBe(expected);
      expect(replaceCompletedEmoji(`:${code}:`, code.length + 2, `:${code}:`, catalog)?.value, code).toBe(expected.char);
    }
  });

  it("includes Emoji 17 additions, all 25 handshake tones, flags and long ZWJ sequences", () => {
    for (const hex of ["1FAEA", "1FAC8", "1F6D8", "1F1F9-1F1F7", "1F3F4-200D-2620"]) {
      expect(catalog.byHexcode.has(hex), hex).toBe(true);
    }
    const handshake = catalog.byHexcode.get("1F91D")!;
    expect(getEmojiVariants(handshake, catalog)).toHaveLength(26);
    expect(handshake.variants!.some((entry) => entry.tones?.length === 2 && entry.tones[0] !== entry.tones[1])).toBe(true);
    expect(Math.max(...catalog.all.map((entry) => entry.aliases.reduce((max, alias) => Math.max(max, alias.length), entry.shortcode.length)))).toBeLessThanOrEqual(256);
  });

  it("keeps explicit searched and recent tones when the session default changes", () => {
    const base = catalog.byHexcode.get("1F44D")!;
    const selected = selectEmojiTone(base, 3, catalog);
    expect(selected.tones).toEqual([3]);
    expect(selectEmojiTone(selected, 5, catalog)).toBe(selected);
    const raw = ["\u{1F44D}", selected.char, catalog.byChar.get("\u{1F91D}")!.variants!.find((entry) => entry.tones?.length === 2)!.char];
    const kept = readRecentEmoji({ getItem: () => JSON.stringify(raw), setItem: () => undefined });
    expect(kept).toEqual(raw);
    expect(recentEmojiEntries(kept, catalog)).toHaveLength(3);
    expect(selectEmojiTone(recentEmojiEntries(kept, catalog)[1]!, 1, catalog)).toBe(selected);
  });

  it("keeps isolated skin metadata in tone controls and never inserts a second modifier into an emoji", () => {
    expect(catalog.byShortcode.get("skin-tone-2")?.char).toBe("\u{1F3FB}");
    expect(catalog.byShortcode.get("skin-tone-3")?.char).toBe("\u{1F3FC}");
    for (const prefix of ["", "\u{1F44D}", "\u{1F44D}\u{1F3FF}", "text "]) {
      const value = `${prefix}:tone3:`;
      expect(replaceCompletedEmoji(value, value.length, value, catalog)).toBeNull();
    }
    expect(emojiShortcodeMatches("tone", [], 8, catalog).every((entry) => entry.group !== 2)).toBe(true);
    expect(replaceCompletedEmoji(":skin-tone-6:", 13, ":skin-tone-6:", catalog)).toBeNull();
  });

  it("bounds full-set shortcode suggestions and keeps the explicit legacy index isolated", () => {
    expect(emojiShortcodeMatches("flag", [], 1000, catalog)).toHaveLength(8);
    expect(emojiShortcodeMatches("tur", [], 8, catalog).length).toBeGreaterThan(0);
    expect(replaceCompletedEmoji(":joy:", 5, ":joy:", null)?.entry).toBe(EMOJI.find((entry) => entry.shortcode === "joy"));
  });
});

describe("complete local artwork and raw-text preservation", () => {
  it("has local Twemoji drawings for all 3944 full emoji and swatches for exactly nine components", () => {
    let drawn = 0;
    let swatches = 0;
    for (const entry of catalog.all) {
      if (graphics.has(entry.hexcode!)) drawn += 1;
      else { expect(emojiComponentSwatch(entry.char), entry.hexcode).not.toBeNull(); swatches += 1; }
    }
    expect(drawn).toBe(3944);
    expect(swatches).toBe(9);
  });

  it("names a drawing file with the same hexcode the UI computes and renders one SVG document", () => {
    for (const [char, hex] of Object.entries(qualified.glyphs)) {
      const raw = [...char].map((point) => point.codePointAt(0)!.toString(16)).join("-");
      expect(normalizedHexcode(raw), hex).toBe(normalizedEmojiHex(char));
    }
    const first = [...graphics.values()][0]!;
    expect(renderEmojiSvg(first)).toMatch(/^<svg xmlns="http:\/\/www\.w3\.org\/2000\/svg" viewBox="0 0 \d/);
  });

  it("keeps pinned SVG bodies free of scripts, event handlers and remote references", () => {
    for (const graphic of graphics.values()) {
      expect(graphic.body).not.toMatch(/<(?:script|foreignObject)\b|\son[a-z]+\s*=|(?:href|url\()\s*=?["']?(?:https?:|data:|\/\/)/iu);
      expect(graphic.width).toBeGreaterThan(0);
      expect(graphic.height).toBeGreaterThan(0);
    }
  });

  it("splits all qualified sequences whole without losing any text or starting inside a ZWJ sequence", () => {
    for (const entry of catalog.all) {
      const value = `before ${entry.char} after`;
      const parts = splitEmojiText(value);
      expect(parts.map((part) => part.value).join(""), entry.hexcode).toBe(value);
      expect(parts.filter((part) => part.kind === "emoji").map((part) => part.value), entry.hexcode).toEqual([entry.char]);
      expect(emojiOnlyCount(entry.char, catalog), entry.hexcode).toBe(1);
    }
  });

  it("preserves plain default-text symbols and explicit FE0E presentation without partial decoration", () => {
    for (const text of ["\u00A9", "\u2764", "\u00A9\uFE0E", "\u2764\uFE0E", "\u{1F44D}\uFE0E"]) {
      expect(splitEmojiText(text), text).toEqual([{ kind: "text", value: text }]);
      expect(emojiOnlyCount(text, catalog), text).toBeNull();
    }
    expect(emojiOnlyCount("#\uFE0F\u20E3 0\uFE0F\u20E3", catalog)).toBe(2);
    expect(emojiOnlyCount("Copyright \u00A9 2026", catalog)).toBeNull();
  });
});

describe("lazy catalog coordination", () => {
  it("does no work before an emoji action and shares the first load across concurrent readers", async () => {
    const load = vi.fn(async () => catalog);
    const cache = createEmojiCatalogCache(load);
    expect(load).not.toHaveBeenCalled();
    const first = cache.load(), second = cache.load();
    expect(first).toBe(second);
    expect(cache.store.getState().phase).toBe("loading");
    await first;
    expect(load).toHaveBeenCalledTimes(1);
    expect(await cache.load()).toBe(catalog);
    expect(load).toHaveBeenCalledTimes(1);
  });

  it("keeps load failure visible until an explicit retry and then retains the completed dataset", async () => {
    const load = vi.fn().mockRejectedValueOnce(new Error("unavailable local chunk")).mockResolvedValue(catalog);
    const cache = createEmojiCatalogCache(load);
    await expect(cache.load()).rejects.toThrow("unavailable local chunk");
    expect(cache.store.getState().phase).toBe("failed");
    expect(load).toHaveBeenCalledTimes(1);
    expect(await cache.load()).toBe(catalog);
    expect(cache.store.getState().phase).toBe("ready");
  });
});
