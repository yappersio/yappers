// The language of a user-written string (Space, channel, category and person
// names) inside an uppercase role (design-system 3.6). User content never
// forces English: it inherits the document's language, so "Gece Ekibi" in a
// Turkish UI uppercases with dotted capitals ("EKIBI" with both I dotted).
// Only a name with letters that exist in Turkish and not in English is marked
// Turkish in every UI, so "Sisli" with its Turkish letters keeps its dotted
// capital I in an English one.
// English-only UI words (the brand, "Build") carry `lang="en"` where they
// are rendered, never through this.

/** Dotless i, dotted capital I, s-cedilla and g-breve, both cases. */
const TURKISH_LETTERS = /[\u0131\u0130\u015f\u015e\u011f\u011e]/;

/** The `lang` to put on a user-written string: Turkish, or none (it inherits the document's). */
export function userTextLang(text: string): "tr" | undefined {
  return TURKISH_LETTERS.test(text) ? "tr" : undefined;
}

/** Letters of Turkish, including those it shares with other languages. */
const TITLE_TURKISH_LETTERS = /[çÇğĞıİöÖşŞüÜ]/u;

/**
 * The `lang` of a Space or channel title in a look's capital-letter slot: Turkish only when the title
 * has a Turkish letter, English otherwise, never the UI's -- so "Bitcoin" is "BITCOIN" in a Turkish UI
 * and "Gölbaşı" keeps its dotted capitals in an English one.
 */
export function titleTextLang(text: string): "tr" | "en" {
  return TITLE_TURKISH_LETTERS.test(text) ? "tr" : "en";
}

/**
 * The locale to case-map a name with outside the DOM (initials, Space codes,
 * canvas art): its own, else English, never the UI's, so a cached picture
 * never changes when the UI language does.
 */
export function userTextLocale(text: string): "tr" | "en" {
  return userTextLang(text) ?? "en";
}
