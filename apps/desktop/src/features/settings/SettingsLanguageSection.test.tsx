import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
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
 * quote), in document order: [before the first row, system-default row,
 * English row, Türkçe row].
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
  it.each(["en", "tr"] as const)("keeps %s device/immediate scope and named choices without a duplicate header caption", (locale) => {
    const html = render(locale, [locale]);
    expect(html).not.toContain('data-part="description"');
    expect(html).toContain(locale === "en" ? "Applies immediately, on this device only." : "Yalnızca bu cihazda, hemen uygulanır.");
    expect(html).toContain("English");
    expect(html).toContain("Türkçe");
    expect(html).toContain('type="radio"');
  });
  it("shows all three options with System default checked by default", () => {
    const html = render("system", ["en-US"]);
    const [, systemChunk, englishChunk, turkishChunk] = optionChunks(html);

    expect(html).toContain("Language &amp; region");

    expect(systemChunk).toContain("System default (English)");
    expect(checked(systemChunk)).toBe(true);

    expect(englishChunk).toContain(">English<");
    expect(checked(englishChunk)).toBe(false);

    expect(turkishChunk).toContain("Türkçe");
    expect(checked(turkishChunk)).toBe(false);
  });

  it("checks the English option when English is explicitly chosen", () => {
    const html = render("en", ["tr-TR"]);
    const [, systemChunk, englishChunk, turkishChunk] = optionChunks(html);

    // The system row still explains what "system" would resolve to here,
    // even though it is not the checked option.
    expect(systemChunk).toContain("System default (Türkçe)");
    expect(checked(systemChunk)).toBe(false);

    expect(englishChunk).toContain(">English<");
    expect(checked(englishChunk)).toBe(true);

    expect(checked(turkishChunk)).toBe(false);
  });

  it("checks the Türkçe option when Türkçe is explicitly chosen", () => {
    const html = render("tr", ["en-US"]);
    const [, systemChunk, englishChunk, turkishChunk] = optionChunks(html);

    expect(checked(systemChunk)).toBe(false);
    expect(checked(englishChunk)).toBe(false);
    expect(turkishChunk).toContain("Türkçe");
    expect(checked(turkishChunk)).toBe(true);
  });

  it("always shows English and Türkçe in their own native names, even in the Turkish UI", () => {
    const html = render("tr", ["tr-TR"]);
    expect(html).toContain(">English<");
    expect(html).toContain("Türkçe");
    // The section chrome itself is in Turkish.
    expect(html).toContain("Dil ve bölge");
  });
});
