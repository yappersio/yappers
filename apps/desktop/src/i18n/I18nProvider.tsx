import { createContext, useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import { saveAccountNoticeLanguage } from "../bridge/accountNoticeBridge";
import { syncTrayLocale } from "../bridge/trayLocaleBridge";

import { enCatalog } from "./catalogs/en";
import { loadCatalog, loadedCatalog } from "./catalogs/loadCatalog";
import { preferredLocale } from "./locale";
import {
  resolveLocalePreference,
  writeLocalePreference,
  type LocalePreference,
} from "./localePreference";
import type { Locale, MessageCatalog } from "./types";

const localeTags: Record<Locale, string> = {
  en: "en-US",
  tr: "tr-TR",
};

interface I18nContextValue {
  locale: Locale;
  localeTag: string;
  messages: MessageCatalog;
  /** The device's stored language choice: "system", or a pinned locale. */
  preference: LocalePreference;
  /** What `preference: "system"` currently resolves to on this device. */
  systemLocale: Locale;
  /** Changes the language choice: persists it, updates state, and applies it. */
  setPreference(next: LocalePreference): void;
}

const I18nContext = createContext<I18nContextValue | null>(null);

export function I18nProvider({
  initialPreference,
  systemLanguages,
  children,
}: {
  /** Seeds the provider's internal preference state on first render only
   *  -- later changes go through `setPreference`, not through this prop,
   *  exactly like any other `useState(initialValue)`. */
  initialPreference: LocalePreference;
  systemLanguages: readonly string[];
  children: ReactNode;
}) {
  const [preference, setPreferenceState] = useState<LocalePreference>(initialPreference);
  const locale = resolveLocalePreference(preference, systemLanguages);
  const systemLocale = preferredLocale(systemLanguages);
  useEffect(() => { void syncTrayLocale(locale); }, [locale]);

  const value = useMemo<I18nContextValue>(
    () => ({
      locale,
      localeTag: localeTags[locale],
      // The mount loads the first locale's catalog before rendering; a picked one before applying.
      messages: loadedCatalog(locale) ?? enCatalog,
      preference,
      systemLocale,
      setPreference: (next: LocalePreference) => {
        writeLocalePreference(next);
        // The active account's light notices follow its own language; "system" stores none.
        void saveAccountNoticeLanguage(next === "system" ? null : next);
        const resolved = resolveLocalePreference(next, systemLanguages);
        const apply = () => {
          setPreferenceState(next);
          if (typeof document !== "undefined") document.documentElement.lang = resolved;
        };
        if (loadedCatalog(resolved) !== null) apply();
        else void loadCatalog(resolved).then(apply, apply);
      },
    }),
    [locale, preference, systemLocale, systemLanguages],
  );

  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>;
}

/** The i18n context, or null outside an I18nProvider: for shared primitives that must render standalone. */
export function useOptionalI18n(): I18nContextValue | null {
  return useContext(I18nContext);
}

export function useI18n(): I18nContextValue {
  const value = useContext(I18nContext);
  if (value === null) {
    throw new Error("useI18n must be used within I18nProvider");
  }
  return value;
}
