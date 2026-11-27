import { GifSearchSettings } from "./GifSearchSettings";
import { SettingsPage } from "./SettingsPage";
import { useI18n } from "../../i18n/I18nProvider";

/** Settings > Chat: the user's own GIF provider key. */
export function SettingsChatSection() {
  const { messages } = useI18n();
  const text = messages.settings;
  return (
    <SettingsPage titleId="settings-chat-title" title={text.chatTitle}>
      <GifSearchSettings />
    </SettingsPage>
  );
}
