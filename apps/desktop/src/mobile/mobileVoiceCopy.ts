import { useI18n } from "../i18n/I18nProvider";

/** The mobile voice UI's words, from the shared catalog. */
export function useMobileVoiceCopy() {
  return useI18n().messages.mobile.voice;
}
