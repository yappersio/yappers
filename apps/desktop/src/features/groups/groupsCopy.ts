import { useI18n } from "../../i18n/I18nProvider";

/** The group chat's words, from the shared catalog. */
export function useGroupsCopy() {
  return useI18n().messages.groups;
}
