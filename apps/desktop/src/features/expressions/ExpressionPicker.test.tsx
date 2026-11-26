import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";
import { ExpressionPicker } from "./ExpressionPicker";
import { BUILTIN_STICKER_PACKS } from "./builtinStickerPacks";
import { shownExpressionTab, useExpressionSession, visibleExpressionTabs } from "./expressionSessionStore";

function render(locale: "en" | "tr" = "en", initialTab?: "gif" | "sticker" | "emoji"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ExpressionPicker onPickEmoji={() => {}} portal={false} defaultOpen initialTab={initialTab} />
    </I18nProvider>,
  );
}

afterEach(() => useExpressionSession.getState().reset());

describe("the expressions picker", () => {
  it("names its trigger and its surface, and opens on the emoji tab", () => {
    const html = render();
    expect(byRole(html, "button", "Emoji and stickers")).not.toBeNull();
    expect(byRole(html, "dialog", "Expressions")).not.toBeNull();
    expect(byRole(html, "searchbox", "Search emoji")).not.toBeNull();
  });

  it("shows the built-in packs first on the sticker tab, in the reader's language", () => {
    const pack = BUILTIN_STICKER_PACKS[0];
    expect(render("en", "sticker")).toContain(pack.title.en);
    expect(render("tr", "sticker")).toContain(pack.title.tr);
  });
});

// GIPHY is hidden (owner decision 2026-11-27): no GIF tab, no GIPHY mark,
// and a remembered GIF tab opens Stickers instead.
describe("the hidden GIF tab", () => {
  it("has no GIF tab and no GIPHY attribution", () => {
    for (const locale of ["en", "tr"] as const) {
      const html = render(locale, "gif");
      expect(byRole(html, "radio", "GIFs")).toBeNull();
      expect(byRole(html, "radio", "GIF'ler")).toBeNull();
      expect(html).not.toContain("hub-giphy-mark");
      expect(html).not.toContain("Loading GIFs");
    }
    expect(render("en", "gif")).toContain("Search stickers");
  });

  it("keeps all three tabs for when GIPHY comes back", () => {
    expect(visibleExpressionTabs(false)).toEqual(["sticker", "emoji"]);
    expect(visibleExpressionTabs(true)).toEqual(["gif", "sticker", "emoji"]);
    expect(shownExpressionTab("gif", false)).toBe("sticker");
    expect(shownExpressionTab("gif", true)).toBe("gif");
    expect(shownExpressionTab("emoji", false)).toBe("emoji");
  });
});

// Review M11: Cancel in the GIF privacy dialog never strands the picker on
// an unconfirmed GIF tab.
describe("the GIF privacy Cancel", () => {
  it("falls back to Emoji from a picker that opened on GIFs and keeps any other tab", async () => {
    const { tabAfterGifCancel } = await import("./ExpressionPicker");
    expect(tabAfterGifCancel("gif")).toBe("emoji");
    expect(tabAfterGifCancel("sticker")).toBe("sticker");
    expect(tabAfterGifCancel("emoji")).toBe("emoji");
  });
});
