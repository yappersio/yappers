import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, parseMarkup, textContent, type MarkupNode } from "../../test/markup";
import { buildEmojiGraphics } from "../../../scripts/build-emoji-graphics.mjs";
import { normalizedEmojiHex } from "../../shared/emoji/emojiUnicode";
import { useEmojiCatalog } from "./emojiCatalog";
import { DEFAULT_EMOJI_RECENTS } from "./emojiModel";
import { buildEmojiCatalog } from "./emojiCatalogData";
import { EmojiPicker, handleEmojiSearchKey, shownEmojiCategory, type EmojiPickerProps } from "./EmojiPicker";

const stored = vi.hoisted(() => ({ recents: [] as string[], phase: "ready" as "ready" | "loading" | "failed",
  catalog: null as import("./emojiCatalog").EmojiCatalog | null,
  graphics: null as ReadonlyMap<string, { body: string; width: number; height: number }> | null }));
vi.mock("./emojiModel", async (original) => ({
  ...(await original<typeof import("./emojiModel")>()), readRecentEmoji: () => stored.recents,
}));
vi.mock("./emojiCatalog", async (original) => ({
  ...(await original<typeof import("./emojiCatalog")>()),
  useEmojiCatalog: vi.fn(() => ({ phase: stored.phase, catalog: stored.phase === "ready" ? stored.catalog : null, error: null })),
}));
vi.mock("../../shared/emoji/emojiGraphics", async (original) => ({
  ...(await original<typeof import("../../shared/emoji/emojiGraphics")>()),
  emojiGraphicUrl: (char: string) => stored.graphics?.has(normalizedEmojiHex(char)) === true
    ? `/emoji/${normalizedEmojiHex(char)}.svg` : null,
}));
beforeAll(() => { [stored.catalog, stored.graphics] = [buildEmojiCatalog(), buildEmojiGraphics()]; });
beforeEach(() => { stored.recents = []; stored.phase = "ready"; vi.mocked(useEmojiCatalog).mockClear(); });
afterEach(() => { vi.unstubAllGlobals(); });

function render(props: Partial<EmojiPickerProps> = {}, locale: "en" | "tr" = "en"): string {
  return renderToStaticMarkup(<I18nProvider initialPreference={locale} systemLanguages={[locale]}>
    <EmojiPicker onPick={() => {}} portal={false} defaultOpen {...props} />
  </I18nProvider>);
}
function cells(html: string): MarkupNode[] {
  const found: MarkupNode[] = [];
  const visit = (node: MarkupNode) => {
    if (node.attrs["data-scope"] === "emoji-picker" && node.attrs["data-part"] === "emoji") found.push(node);
    node.children.forEach(visit);
  };
  visit(parseMarkup(html)); return found;
}

const FIRE_CHAR = String.fromCodePoint(0x1f525);
const UNICORN_CHAR = String.fromCodePoint(0x1f984);

describe("the full emoji picker", () => {
  it("opens the existing popover only after a press, without reading the catalog while closed", () => {
    const html = render({ portal: true, defaultOpen: false });
    expect(byRole(html, "button", "Emoji")?.attrs["aria-expanded"]).toBe("false");
    expect(byRole(html, "dialog", "Emoji picker")).toBeNull();
    expect(useEmojiCatalog).not.toHaveBeenCalled();
  });
  it("cannot open while disabled", () => {
    expect(byRole(render({ disabled: true }), "button", "Emoji")?.attrs.disabled).toBeDefined();
  });
  it("shows a bounded grid from the full catalog, with categories and six session tone choices", () => {
    const html = render();
    expect(byRole(html, "dialog", "Emoji picker")).not.toBeNull();
    expect(byRole(html, "searchbox", "Search emoji")).not.toBeNull();
    expect(stored.catalog!.stats.total).toBe(3953);
    expect(cells(html).length).toBeGreaterThan(8);
    expect(cells(html).length).toBeLessThanOrEqual(96);
    // With nothing used yet the Recent tab shows the popular set, the thumbs up first.
    expect(byRole(html, "button", `Add ${stored.catalog!.byChar.get(DEFAULT_EMOJI_RECENTS[0]!)!.en}`)).not.toBeNull();
    expect(byRole(html, "toolbar", "Emoji categories")).not.toBeNull();
    expect(byRole(html, "button", "Flags")).not.toBeNull();
    expect(byRole(html, "radiogroup", "Skin tone")).not.toBeNull();
    expect(byRole(html, "radio", "Dark skin tone")).not.toBeNull();
  });
  it("keeps one grid Tab stop and recent raw glyphs first", () => {
    stored.recents = ["\u{1F525}", "\u2764\ufe0f"];
    const rows = cells(render());
    expect(rows.filter((cell) => cell.attrs.tabindex === "0")).toHaveLength(1);
    expect(rows.slice(0, 2).map(textContent)).toEqual(stored.recents);
  });
  it("opens on Recent, filled with the popular set when nothing was used, and searches across All (owner 2026-10-03)", () => {
    stored.recents = ["\u{1F525}"];
    expect(byRole(render(), "button", "Recently used")?.attrs["aria-pressed"]).toBe("true");
    stored.recents = [];
    expect(byRole(render(), "button", "Recently used")?.attrs["aria-pressed"]).toBe("true");
    expect(cells(render()).slice(0, 10).map(textContent)).toEqual([...DEFAULT_EMOJI_RECENTS]);
    stored.recents = [FIRE_CHAR, UNICORN_CHAR];
    expect(cells(render()).slice(0, 4).map(textContent)).toEqual([FIRE_CHAR, UNICORN_CHAR, DEFAULT_EMOJI_RECENTS[0], DEFAULT_EMOJI_RECENTS[1]]);
    // Typing shows All whatever tab was chosen; clearing the search shows that tab again.
    expect(shownEmojiCategory("recent", true)).toBe("all");
    expect(shownEmojiCategory(3, true)).toBe("all");
    expect(shownEmojiCategory("recent", false)).toBe("recent");
    expect(shownEmojiCategory(3, false)).toBe(3);
  });
  it("keeps isolated tone and hair components out of normal insertion even in recents", () => {
    const components = stored.catalog!.entries.filter((entry) => entry.group === 2);
    expect(components).toHaveLength(9);
    stored.recents = components.map((entry) => entry.char);
    const html = render();
    const offered = cells(html).map((cell) => cell.attrs["data-emoji"]);
    for (const component of components) expect(offered, component.shortcode).not.toContain(component.char);
    expect(offered[0]).toBe(DEFAULT_EMOJI_RECENTS[0]);
    expect(byRole(html, "radio", "Dark skin tone")).not.toBeNull();
  });
  it("waits for the full metadata and offers Retry without a limited fallback", () => {
    stored.phase = "loading";
    expect(cells(render())).toHaveLength(0);
    expect(render()).toContain("Loading emoji");
    stored.phase = "failed";
    expect(cells(render())).toHaveLength(0);
    expect(byRole(render(), "button", "Retry emoji")).not.toBeNull();
    stored.phase = "ready";
  });
  it("uses Turkish labels for categories, tones and maintained emoji names", () => {
    const html = render({}, "tr");
    expect(byRole(html, "dialog", "Emoji se\u00e7ici")).not.toBeNull();
    expect(byRole(html, "searchbox", "Emoji ara")).not.toBeNull();
    expect(byRole(html, "button", "Bayraklar")).not.toBeNull();
    expect(byRole(html, "radio", "Koyu ten rengi")).not.toBeNull();
    const first = stored.catalog!.byChar.get(DEFAULT_EMOJI_RECENTS[0]!)!;
    expect(byRole(html, "button", `${first.tr} ekle`)).not.toBeNull();
  });
});

describe("emoji search keyboard ownership", () => {
  class SearchInput extends EventTarget { type = "search"; }
  const event = (target: EventTarget, key = "Enter", nativeEvent = { isComposing: false, keyCode: 13 }) => ({
    target, key, ctrlKey: false, altKey: false, metaKey: false, nativeEvent, preventDefault: vi.fn() });

  it("does not consume Enter bubbling from the native Clear search button", () => {
    vi.stubGlobal("HTMLInputElement", SearchInput);
    const clear = event(new EventTarget());
    const pick = vi.fn();
    handleEmojiSearchKey(clear, stored.catalog!.entries[0], pick, vi.fn());
    expect(pick).not.toHaveBeenCalled();
    expect(clear.preventDefault).not.toHaveBeenCalled();
  });
  it("handles Enter and Down from the actual search input", () => {
    vi.stubGlobal("HTMLInputElement", SearchInput);
    const pick = vi.fn();
    const focus = vi.fn();
    const first = stored.catalog!.entries[0];
    handleEmojiSearchKey(event(new SearchInput()), first, pick, focus);
    handleEmojiSearchKey(event(new SearchInput(), "ArrowDown"), first, pick, focus);
    expect(pick).toHaveBeenCalledExactlyOnceWith(first);
    expect(focus).toHaveBeenCalledTimes(1);
  });
  it("ignores the Enter WebKit sends for an IME commit", () => {
    vi.stubGlobal("HTMLInputElement", SearchInput);
    const pick = vi.fn();
    const commit = event(new SearchInput(), "Enter", { isComposing: false, keyCode: 229 });
    handleEmojiSearchKey(commit, stored.catalog!.entries[0], pick, vi.fn());
    expect(pick).not.toHaveBeenCalled();
    expect(commit.preventDefault).not.toHaveBeenCalled();
  });
});
