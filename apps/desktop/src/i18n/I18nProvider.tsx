import { createContext, useContext, useMemo, type ReactNode } from "react";

import { enCatalog } from "./catalogs/en";
import { trCatalog } from "./catalogs/tr";
import { resolveLocale } from "./locale";
import type { Locale, MessageCatalog } from "./types";

const catalogs: Record<Locale, MessageCatalog> = {
  en: enCatalog,
  tr: trCatalog,
};

const localeTags: Record<Locale, string> = {
  en: "en-US",
  tr: "tr-TR",
};

interface I18nContextValue {
  locale: Locale;
  localeTag: string;
  messages: MessageCatalog;
}

const I18nContext = createContext<I18nContextValue | null>(null);

export function I18nProvider({
  locale,
  children,
}: {
  locale: Locale;
  children: ReactNode;
}) {
  const resolvedLocale = resolveLocale(locale);
  const value = useMemo<I18nContextValue>(
    () => ({
      locale: resolvedLocale,
      localeTag: localeTags[resolvedLocale],
      messages: catalogs[resolvedLocale],
    }),
    [resolvedLocale],
  );

  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>;
}

export function useI18n(): I18nContextValue {
  const value = useContext(I18nContext);
  if (value === null) {
    throw new Error("useI18n must be used within I18nProvider");
  }
  return value;
}
