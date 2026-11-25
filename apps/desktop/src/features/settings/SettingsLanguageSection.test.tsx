import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";
import type { LocalePreference } from "../../i18n/localePreference";
import { SettingsLanguageSection } from "./SettingsLanguageSection";

function render(initialPreference: LocalePreference, systemLanguages: readonly string[]) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={initialPreference} systemLanguages={systemLanguages}>
      <SettingsLanguageSection />
    </I18nProvider>,
  );
}

/**
 * Splits the rendered markup into one chunk per radio row (`HubRadioGroup`'s
 * `data-part="item"`, distinct from `item-input`/`item-label` by the closing
 * quote), in document order: [before the first row, system-default row, then
 * every language in `supportedLocales` order].
 */
function optionChunks(html: string): string[] {
  return html.split('data-part="item"');
}

/**
 * Whether a row is the checked one: `\b` excludes `HubRadioGroup`'s own
 * `data-state="unchecked"` (which contains the substring "checked") on every
 * other row, matching only the real `checked` state or input attribute.
 */
function checked(chunk: string): boolean {
  return /\bchecked\b/.test(chunk);
}

describe("SettingsLanguageSection", () => {
  it("offers System default plus exactly the six supported languages", () => {
    const html = render("system", ["en-US"]);
    const [, systemChunk, ...languageChunks] = optionChunks(html);
    expect(languageChunks).toHaveLength(6);
    expect(systemChunk).toContain("System default (English)");
    expect(checked(systemChunk)).toBe(true);
  });

  it("shows every language in its own name with the current UI name under it", () => {
    const html = render("en", ["en-US"]);
    const [, systemChunk, english, turkish, german, spanish, french, portuguese] = optionChunks(html);
    expect(checked(systemChunk)).toBe(false);
    expect(english).toContain(">English<");
    expect(english).toContain(">English<");
    expect(turkish).toContain("Türkçe");
    expect(turkish).toContain("Turkish");
    expect(german).toContain("Deutsch");
    expect(german).toContain("German");
    expect(spanish).toContain("Español");
    expect(spanish).toContain("Spanish");
    expect(french).toContain("Français");
    expect(french).toContain("French");
    expect(portuguese).toContain("Português (Brasil)");
    expect(portuguese).toContain("Portuguese (Brazil)");
    expect(checked(english)).toBe(true);
  });

  it("checks the German option when German is explicitly chosen", () => {
    const html = render("de", ["tr-TR"]);
    const [, systemChunk, english, turkish, german] = optionChunks(html);
    expect(systemChunk).toContain("Systemstandard (Türkisch)");
    expect(checked(systemChunk)).toBe(false);
    expect(checked(english)).toBe(false);
    expect(checked(turkish)).toBe(false);
    expect(german).toContain("Deutsch");
    expect(checked(german)).toBe(true);
  });

  it("keeps native names while naming them in Turkish", () => {
    const html = render("tr", ["tr-TR"]);
    expect(html).toContain("Deutsch");
    expect(html).toContain("Almanca");
    expect(html).toContain("Português (Brasil)");
    expect(html).toContain("Portekizce (Brezilya)");
    expect(byRole(html, "heading", "Dil")).not.toBeNull();
  });
});
