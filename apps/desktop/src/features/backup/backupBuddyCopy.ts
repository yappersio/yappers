import { useI18n } from "../../i18n/I18nProvider";
export function useBackupBuddyCopy() {
  return useI18n().messages.backupBuddy;
}
