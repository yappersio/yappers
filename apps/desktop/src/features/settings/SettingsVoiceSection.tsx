import { useI18n } from "../../i18n/I18nProvider";
import { ScopedVoiceSettings } from "../scopedSpaces/ScopedVoiceSettings";
import { SettingsGroup, SettingsPage } from "./SettingsPage";
import { SettingsKeyboardGroup } from "./SettingsKeyboardGroup";

/** The settings page's own voice section (plan slice V9, design-system 10.12.5): the same device and push-to-talk controls the voice panel's gear opens, plus the fixed mute/deafen keys. Kept on this device. */
export function SettingsVoiceSection() {
  const { messages } = useI18n();
  const text = messages.settings;

  return (
    <SettingsPage
      titleId="settings-voice-title"
      scope={text.scopeDevice}
      title={text.voiceTitle}
      description={text.voiceDescription}
    >
      <SettingsGroup>
        <ScopedVoiceSettings />
      </SettingsGroup>
      <SettingsKeyboardGroup />
    </SettingsPage>
  );
}
