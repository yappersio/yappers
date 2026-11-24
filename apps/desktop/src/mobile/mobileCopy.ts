import { useI18n } from "../i18n/I18nProvider";

/** The mobile shell's words, from the shared catalog. */
export function useMobileCopy() {
  return useI18n().messages.mobile.shell;
}
