import { useI18n } from "../i18n/I18nProvider";

/** The mobile home's words, from the shared catalog. */
export function useMobileHomeCopy() {
  return useI18n().messages.mobile.home;
}
