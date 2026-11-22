import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";
import { ExpressionPicker } from "./ExpressionPicker";
import { useExpressionSession } from "./expressionSessionStore";

/** Node's file reader, typed locally (the desktop app has no Node type definitions). */
const nodeFs: string = "node:fs";
const { readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
};

function render(locale: "en" | "tr" = "en", initialTab?: "gif" | "sticker" | "emoji"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ExpressionPicker onPickEmoji={() => {}} portal={false} defaultOpen initialTab={initialTab} />
    </I18nProvider>,
  );
}

function expectGiphyMarks(html: string): void {
  const marks = html.match(/<img [^>]*hub-giphy-mark[^>]*>/g) ?? [];
  expect(marks).toHaveLength(2);
  for (const mark of marks) expect(mark).toContain('alt="Powered By GIPHY"');
  expect(marks.filter((m) => m.includes('data-variant="on-dark"'))).toHaveLength(1);
  expect(marks.filter((m) => m.includes('data-variant="on-light"'))).toHaveLength(1);
}

afterEach(() => useExpressionSession.getState().reset());

describe("the GIPHY mark theme switch", () => {
  it("shows the dark-background mark unless the scheme is light, and the light one then", () => {
    const css = readFileSync(new URL("./expressions.css", import.meta.url), "utf8");
    expect(css).toContain(
      ':root:not([data-hub-scheme="light"]) .hub-giphy-mark[data-variant="on-dark"]',
    );
    expect(css).toContain(':root[data-hub-scheme="light"] .hub-giphy-mark[data-variant="on-light"]');
    expect(css).toMatch(/\.hub-giphy-mark \{\s*display: none;/);
  });
});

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

  it("shows the empty sticker tab until stickers exist", () => {
    expect(render("en", "sticker")).toContain("No stickers yet.");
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
