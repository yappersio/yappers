import { useI18n } from "../../i18n/I18nProvider";
import { HelpRelaySwitch } from "../screenShare/HelpRelaySwitch";
import { ScopedVoiceMicTestPanel } from "../scopedSpaces/ScopedVoiceMicTestPanel";
import { ScopedVoiceNoiseSuppression } from "../scopedSpaces/ScopedVoiceNoiseSuppression";
import { ScopedVoiceSettings } from "../scopedSpaces/ScopedVoiceSettings";
import { SettingsGroup, SettingsPage } from "./SettingsPage";
import { SettingsKeyboardGroup } from "./SettingsKeyboardGroup";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

/**
 * The settings page's own voice section (plan slice V9, design-system 10.12.5): the same device
 * and push-to-talk controls the voice panel's gear opens, the AI noise suppression switch, the
 * microphone test (test round 1, T27: its level meter, sensitivity and Hear myself, running while
 * the section is open), Help relay streams (T13: this device passes the streams it watches on) and
 * the fixed mute/deafen keys. Kept on this device.
 */
export function SettingsVoiceSection() {
  const { messages } = useI18n();
  const text = messages.settings;
  const voice = messages.voice;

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
      <SettingsGroup>
        <ScopedVoiceNoiseSuppression />
      </SettingsGroup>
      <SettingsGroup title={voice.micTestTitle} description={voice.micTestDescription}>
        <ScopedVoiceMicTestPanel />
      </SettingsGroup>
      <SettingsGroup>
        <HelpRelaySwitch />
      </SettingsGroup>
      {isMobileRuntime() ? (
        <p data-scope="settings-page" data-part="note" data-type="caption"
          className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-note">
          {text.voiceDesktopOnly}
        </p>
      ) : <SettingsKeyboardGroup />}
    </SettingsPage>
  );
}
