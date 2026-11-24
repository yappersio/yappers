import { supportedLocales, type Locale } from "./locale";
import type { MessageCatalog } from "./types";

export interface LanguageOption {
  locale: Locale;
  /** The language's own name, always shown first. */
  nativeName: string;
  /** The same language named in the current UI language, shown under it. */
  translatedName: string;
}

/**
 * Every shipped language, in `supportedLocales` order. The picker shows the
 * native name first so a lost reader can find their language even when the
 * current UI language is one they do not read, and the translated name under
 * it for everyone else.
 */
export function languageOptions(settings: MessageCatalog["settings"]): LanguageOption[] {
  return supportedLocales.map((locale) => ({
    locale,
    nativeName: settings.languageNativeNames[locale],
    translatedName: settings.languageNames[locale],
  }));
}
