import type { Locale } from "./types";

export const DEFAULT_LOCALE: Locale = "en";
const supportedLocales: readonly Locale[] = [DEFAULT_LOCALE];

export function resolveLocale(input: unknown): Locale {
  if (typeof input !== "string") return DEFAULT_LOCALE;

  const [language] = input.trim().replaceAll("_", "-").toLowerCase().split("-");
  return supportedLocales.find((locale) => locale === language) ?? DEFAULT_LOCALE;
}
