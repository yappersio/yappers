import { createContext, useContext, useMemo, type ReactNode } from "react";

import { enCatalog } from "./catalogs/en";
import type { Locale, MessageCatalog } from "./types";

const catalogs: Record<Locale, MessageCatalog> = {
  en: enCatalog,
};

const localeTags: Record<Locale, string> = {
  en: "en-US",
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
  const value = useMemo<I18nContextValue>(
    () => ({
      locale,
      localeTag: localeTags[locale],
      messages: catalogs[locale],
    }),
    [locale],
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
