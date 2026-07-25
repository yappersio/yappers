const supportedLocales = ["en"] as const;

export type Locale = (typeof supportedLocales)[number];
export const DEFAULT_LOCALE: Locale = supportedLocales[0];

export function resolveLocale(input: unknown): Locale {
  if (typeof input !== "string") return DEFAULT_LOCALE;

  const [language] = input.trim().replaceAll("_", "-").toLowerCase().split("-");
  return supportedLocales.find((locale) => locale === language) ?? DEFAULT_LOCALE;
}
