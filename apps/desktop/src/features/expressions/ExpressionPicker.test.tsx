import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";
import { ExpressionPicker, expressionTabs, tabAfterGifCancel } from "./ExpressionPicker";
import { useExpressionSession } from "./expressionSessionStore";

const seen = vi.hoisted(() => ({ present: true }));

// Server rendering reads a Zustand store's first snapshot, so the picker test
// drives the presence hook directly; the store's own read/test/remove flows are
// covered in gifKeyPresenceStore.test.ts.
vi.mock("./gifKeyPresenceStore", async (importOriginal) => {
  const original = await importOriginal<typeof import("./gifKeyPresenceStore")>();
  return {
    ...original,
    useGifKeyPresence: <T,>(
      selector: (state: ReturnType<typeof original.useGifKeyPresence.getState>) => T,
    ): T => selector({
      ...original.useGifKeyPresence.getState(),
      present: { giphy: seen.present },
      loading: {},
      refresh: async () => seen.present,
    }),
  };
});

function render(
  locale: "en" | "tr" = "en",
  initialTab?: "gif" | "sticker" | "emoji",
  hasKey = true,
): string {
  seen.present = hasKey;
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ExpressionPicker onPickEmoji={() => {}} portal={false} defaultOpen initialTab={initialTab} />
    </I18nProvider>,
  );
}

function expectGiphyMarks(html: string): void {
  const marks = html.match(/<img [^>]*hub-giphy-mark[^>]*>/g) ?? [];
  expect(marks).toHaveLength(1);
  expect(marks[0]).toContain('alt="Powered By GIPHY"');
}

afterEach(() => {
  useExpressionSession.getState().reset();
});

describe("the expressions picker", () => {
  it("names its trigger and its surface, and opens on the emoji tab", () => {
    const html = render("en", undefined, false);
    expect(byRole(html, "button", "Emoji, GIFs and stickers")).not.toBeNull();
    expect(byRole(html, "dialog", "Expressions")).not.toBeNull();
    expect(byRole(html, "searchbox", "Search emoji")).not.toBeNull();
  });

  it("remembers the last tab for the session and shows the GIF attribution there", () => {
    const html = render("en", "gif", true);
    expect(byRole(html, "button", "GIFs")?.attrs["aria-pressed"] ?? byRole(html, "radio", "GIFs")?.attrs["aria-checked"])
      .toBeTruthy();
    expect(html).toContain("Loading GIFs");
    expectGiphyMarks(html);
  });

  it("translates the tabs and keeps the GIPHY brand line in English", () => {
    const html = render("tr", "gif", true);
    expect(byRole(html, "radio", "GIF'ler")).not.toBeNull();
    expectGiphyMarks(html);
    expect(html).toContain("GIF&#x27;ler yükleniyor");
  });

  // A missing key means no GIF tab and no GIPHY surface at all, including the
  // attribution the tab shows and the page request its body would start.
  it("hides the GIF tab and every GIPHY surface without a saved key", () => {
    const html = render("en", "gif", false);
    expect(byRole(html, "radio", "GIFs")).toBeNull();
    expect(html).not.toContain("Loading GIFs");
    expect(html).not.toContain("Search GIFs");
    expect(html).not.toContain("Powered By GIPHY");
    expect(byRole(html, "searchbox", "Search emoji")).not.toBeNull();
  });

  it("shows the built-in sticker packs on the sticker tab, in the reader's language", () => {
    expect(render("en", "sticker")).toContain("Test dots (placeholder)");
    expect(render("tr", "sticker")).toContain("Test noktaları (geçici)");
  });

  it("puts the sticker-pack guide help button in the picker header on the sticker tab", () => {
    expect(render("en", "sticker")).toContain('aria-label="How to make a sticker pack"');
    expect(render("en", "emoji")).not.toContain('aria-label="How to make a sticker pack"');
  });
});

describe("the expression tab list", () => {
  it("offers GIFs only when its provider has a saved key", () => {
    expect(expressionTabs(true)).toEqual(["gif", "sticker", "emoji"]);
    expect(expressionTabs(false)).toEqual(["sticker", "emoji"]);
  });
});

// Review M11: Cancel in the GIF privacy dialog never strands the picker on
// an unconfirmed GIF tab.
describe("the GIF privacy Cancel", () => {
  it("falls back to Emoji from a picker that opened on GIFs and keeps any other tab", () => {
    expect(tabAfterGifCancel("gif")).toBe("emoji");
    expect(tabAfterGifCancel("sticker")).toBe("sticker");
    expect(tabAfterGifCancel("emoji")).toBe("emoji");
  });
});
