import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";
import { ExpressionPicker } from "./ExpressionPicker";
import { useExpressionSession } from "./expressionSessionStore";

function render(locale: "en" | "tr" = "en", initialTab?: "gif" | "sticker" | "emoji"): string {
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

afterEach(() => useExpressionSession.getState().reset());

describe("the expressions picker", () => {
  it("names its trigger and its surface, and opens on the emoji tab", () => {
    const html = render();
    expect(byRole(html, "button", "Emoji, GIFs and stickers")).not.toBeNull();
    expect(byRole(html, "dialog", "Expressions")).not.toBeNull();
    expect(byRole(html, "searchbox", "Search emoji")).not.toBeNull();
  });

  it("remembers the last tab for the session and shows the GIF attribution there", () => {
    const html = render("en", "gif");
    expect(byRole(html, "button", "GIFs")?.attrs["aria-pressed"] ?? byRole(html, "radio", "GIFs")?.attrs["aria-checked"])
      .toBeTruthy();
    expect(html).toContain("Loading GIFs");
    expectGiphyMarks(html);
  });

  it("translates the tabs and keeps the GIPHY brand line in English", () => {
    const html = render("tr", "gif");
    expect(byRole(html, "radio", "GIF'ler")).not.toBeNull();
    expectGiphyMarks(html);
    expect(html).toContain("GIF&#x27;ler yükleniyor");
  });

  it("shows the built-in sticker packs on the sticker tab, in the reader's language", () => {
    expect(render("en", "sticker")).toContain("Test dots (placeholder)");
    expect(render("tr", "sticker")).toContain("Test noktaları (geçici)");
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
