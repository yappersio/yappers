const supportedLocales = ["en", "tr"] as const;

export type Locale = (typeof supportedLocales)[number];
export const DEFAULT_LOCALE: Locale = supportedLocales[0];

function normalizeLanguageTag(input: string): string {
  const [language] = input.trim().replaceAll("_", "-").toLowerCase().split("-");
  return language;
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
    const normalized = normalizeLanguageTag(language);
    const match = supportedLocales.find((locale) => locale === normalized);
    if (match !== undefined) return match;
  }
  return DEFAULT_LOCALE;
}
