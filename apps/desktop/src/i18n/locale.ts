export const supportedLocales = ["en", "tr", "de", "es", "fr", "pt-BR"] as const;

export type Locale = (typeof supportedLocales)[number];
export const DEFAULT_LOCALE: Locale = supportedLocales[0];

/**
 * The BCP 47 tag every `Intl` call uses for a locale. The UI language code
 * stays the short catalog key; dates, numbers, casing and collation use the
 * language's own regional tag.
 */
export const localeTags: Record<Locale, string> = {
  en: "en-US",
  tr: "tr-TR",
  de: "de-DE",
  es: "es-ES",
  fr: "fr-FR",
  "pt-BR": "pt-BR",
};

/**
 * The supported locale a language tag names, else `null`: `pt`, `pt-BR`,
 * `pt_BR` and `pt-br` all mean `pt-BR`; a region on a language with one
 * catalog (`de-AT`, `es-MX`, `fr-CA`) maps to that language. `en` and `tr`
 * keep their exact codes.
 */
function normalizeLanguageTag(input: string): Locale | null {
  const [language] = input.trim().replaceAll("_", "-").toLowerCase().split("-");
  switch (language) {
    case "en":
      return "en";
    case "tr":
      return "tr";
    case "de":
      return "de";
    case "es":
      return "es";
    case "fr":
      return "fr";
    case "pt":
      return "pt-BR";
    default:
      return null;
  }
}

/**
 * Strict membership check against the exact supported locale codes -- no
 * case-folding or region stripping, unlike `preferredLocale`. Used to
 * validate a value this app wrote itself earlier (e.g. a stored locale
 * preference), where an unsupported value should be treated as absent
 * rather than fuzzily coerced to `DEFAULT_LOCALE`.
 */
export function isLocale(input: string): input is Locale {
  return (supportedLocales as readonly string[]).includes(input);
}

/**
 * Picks the first supported locale among a list of preferences (most
 * preferred first), e.g. `navigator.languages`. A preference that isn't
 * supported does not fall back to `DEFAULT_LOCALE` and count as a match --
 * it is simply skipped in favor of the next preference. Only once every
 * preference has been exhausted does this fall back to `DEFAULT_LOCALE`.
 */
export function preferredLocale(languages: readonly string[] | undefined): Locale {
  if (languages === undefined) return DEFAULT_LOCALE;

  for (const language of languages) {
    const match = normalizeLanguageTag(language);
    if (match !== null) return match;
  }
  return DEFAULT_LOCALE;
}

/** A value from the first language map that has one, else its English value. */
export function localizedValue<T>(
  locale: Locale,
  values: Partial<Record<Locale, T>> & { en: T },
): T {
  return values[locale] ?? values.en;
}
