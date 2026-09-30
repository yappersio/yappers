import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, parseMarkup, textContent, type MarkupNode } from "../../test/markup";

import { EmojiPicker, type EmojiPickerProps } from "./EmojiPicker";
import { EMOJI } from "./emojiData";

// The recents live in the device's storage, which a server render has not got: feed them here.
const stored = vi.hoisted(() => ({ recents: [] as string[] }));
vi.mock("./emojiModel", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./emojiModel")>()),
  readRecentEmoji: () => stored.recents,
}));

const FIRE = "\u{1F525}";
const HEART = "❤️";

function render(props: Partial<EmojiPickerProps> = {}, locale: "en" | "tr" = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <EmojiPicker onPick={() => undefined} portal={false} defaultOpen {...props} />
    </I18nProvider>,
  );
}

/** Every picker part called `name` in `html` or under one node. */
function parts(within: string | MarkupNode, name: string): MarkupNode[] {
  const found: MarkupNode[] = [];
  const visit = (node: MarkupNode) => {
    if (node.attrs["data-scope"] === "emoji-picker" && node.attrs["data-part"] === name) found.push(node);
    for (const child of node.children) visit(child);
  };
  visit(typeof within === "string" ? parseMarkup(within) : within);
  return found;
}

describe("the emoji picker", () => {
  beforeEach(() => {
    stored.recents = [];
  });

  it("is a button that opens a dialog, closed until pressed", () => {
    const html = render({ portal: true, defaultOpen: false });
    const trigger = byRole(html, "button", "Emoji");
    expect(trigger).not.toBeNull();
    expect(trigger?.attrs["aria-haspopup"]).toBe("dialog");
    expect(trigger?.attrs["aria-expanded"]).toBe("false");
    expect(byRole(html, "dialog", "Emoji picker")).toBeNull();
  });

  it("cannot be opened while disabled", () => {
    expect(byRole(render({ disabled: true }), "button", "Emoji")?.attrs.disabled).toBeDefined();
  });

  it("opens on a search field over the whole set, every emoji a named button", () => {
    const html = render();
    expect(byRole(html, "dialog", "Emoji picker")).not.toBeNull();
    expect(byRole(html, "searchbox", "Search emoji")).not.toBeNull();
    expect(parts(html, "emoji")).toHaveLength(EMOJI.length);
    expect(byRole(html, "button", "Add grinning face")).not.toBeNull();
    // With nothing used yet there is one list, and no heading over it.
    expect(parts(html, "section")).toHaveLength(1);
    expect(parts(html, "section-label")).toHaveLength(0);
  });

  it("is one stop for the Tab key: the first emoji, the others reached by the arrows", () => {
    const cells = parts(render(), "emoji");
    expect(cells[0].attrs.tabindex).toBe("0");
    expect(cells.slice(1).every((cell) => cell.attrs.tabindex === "-1")).toBe(true);
  });

  it("shows the recently used emoji first, then the whole set", () => {
    stored.recents = [FIRE, HEART];
    const html = render();
    const sections = parts(html, "section");
    expect(sections).toHaveLength(2);
    expect(parts(html, "section-label").map((label) => textContent(label))).toEqual(["Recently used", "All emoji"]);
    const recent = parts(sections[0], "emoji");
    expect(recent.map((cell) => textContent(cell))).toEqual([FIRE, HEART]);
    expect(recent[0].attrs["aria-label"]).toBe("Add fire");
    // Still one Tab stop, in the first list.
    expect(parts(html, "emoji").filter((cell) => cell.attrs.tabindex === "0")).toHaveLength(1);
    expect(recent[0].attrs.tabindex).toBe("0");
  });

  it("passes over a recent emoji the set does not hold", () => {
    stored.recents = ["\u{1F9EA}\u{1F9EA}", FIRE];
    const sections = parts(render(), "section");
    expect(sections).toHaveLength(2);
    expect(parts(sections[0], "emoji").map((cell) => textContent(cell))).toEqual([FIRE]);
  });

  it("names the emoji in Turkish for a Turkish reader", () => {
    const html = render({}, "tr");
    expect(byRole(html, "dialog", "Emoji seçici")).not.toBeNull();
    expect(byRole(html, "searchbox", "Emoji ara")).not.toBeNull();
    expect(byRole(html, "button", "kırmızı kalp ekle")).not.toBeNull();
  });
});
