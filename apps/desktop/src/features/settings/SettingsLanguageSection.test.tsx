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
 * Splits the rendered markup into one chunk per `<label
 * class="settings-language-option">` (the picker's three radio rows), in
 * document order: [before the first label, system-default row, English
 * row, Türkçe row]. The delimiter's trailing quote keeps it from also
 * matching the fieldset's `settings-language-options` (plural) class.
 */
function optionChunks(html: string): string[] {
  return html.split('class="settings-language-option"');
}

describe("SettingsLanguageSection", () => {
  it("shows all three options with System default checked by default", () => {
    const html = render("system", ["en-US"]);
    const [, systemChunk, englishChunk, turkishChunk] = optionChunks(html);

    expect(html).toContain("Language &amp; region");

    expect(systemChunk).toContain("System default (English)");
    expect(systemChunk).toContain("checked");

    expect(englishChunk).toContain(">English<");
    expect(englishChunk).not.toContain("checked");

    expect(turkishChunk).toContain("Türkçe");
    expect(turkishChunk).not.toContain("checked");
  });

  it("checks the English option when English is explicitly chosen", () => {
    const html = render("en", ["tr-TR"]);
    const [, systemChunk, englishChunk, turkishChunk] = optionChunks(html);

    // The system row still explains what "system" would resolve to here,
    // even though it is not the checked option.
    expect(systemChunk).toContain("System default (Türkçe)");
    expect(systemChunk).not.toContain("checked");

    expect(englishChunk).toContain(">English<");
    expect(englishChunk).toContain("checked");

    expect(turkishChunk).not.toContain("checked");
  });

  it("checks the Türkçe option when Türkçe is explicitly chosen", () => {
    const html = render("tr", ["en-US"]);
    const [, systemChunk, englishChunk, turkishChunk] = optionChunks(html);

    expect(systemChunk).not.toContain("checked");
    expect(englishChunk).not.toContain("checked");
    expect(turkishChunk).toContain("Türkçe");
    expect(turkishChunk).toContain("checked");
  });

  it("always shows English and Türkçe in their own native names, even in the Turkish UI", () => {
    const html = render("tr", ["tr-TR"]);
    expect(html).toContain(">English<");
    expect(html).toContain("Türkçe");
    // The section chrome itself is in Turkish.
    expect(html).toContain("Dil ve bölge");
  });
});
