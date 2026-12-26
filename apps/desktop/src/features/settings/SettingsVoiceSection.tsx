import { useI18n } from "../../i18n/I18nProvider";
import { ControlGlowSwitch } from "../screenShare/ControlGlowSwitch";
import { HelpRelaySwitch } from "../screenShare/HelpRelaySwitch";
import { NativeCaptureSwitch } from "../screenShare/NativeCaptureSwitch";
import { ScopedVoiceMicTestPanel } from "../scopedSpaces/ScopedVoiceMicTestPanel";
import { ScopedVoiceNoiseSuppression } from "../scopedSpaces/ScopedVoiceNoiseSuppression";
import { ScopedVoiceSettings } from "../scopedSpaces/ScopedVoiceSettings";
import { ScopedVoiceSystemEcho } from "../scopedSpaces/ScopedVoiceSystemEcho";
import { SettingsGroup, SettingsPage } from "./SettingsPage";
import { SettingsKeyboardGroup } from "./SettingsKeyboardGroup";
import { PersonalSoundsSection } from "../soundboard/PersonalSoundsSection";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

/**
 * The settings page's own voice section (plan slice V9, design-system 10.12.5): the same device
 * and push-to-talk controls the voice panel's gear opens, the AI noise suppression switch, on
 * Windows and Mac the switch that keeps other apps' sound out of the microphone, the
 * microphone test (test round 1, T27: its level meter, sensitivity and Hear myself, running while
 * the section is open), Help relay streams (T13: this device passes the streams it watches on) and
 * the fixed mute/deafen keys. Kept on this device. "My sounds", the account's own soundboard
 * library (synced across its devices), is managed here too.
 */
export function SettingsVoiceSection() {
  const { messages } = useI18n();
  const text = messages.settings;
  const voice = messages.voice;

  return (
    <SettingsPage
      titleId="settings-voice-title"
      title={text.voiceTitle}
    >
      <SettingsGroup>
        <ScopedVoiceSettings />
      </SettingsGroup>
      <SettingsGroup>
        <ScopedVoiceNoiseSuppression />
        <ScopedVoiceSystemEcho />
      </SettingsGroup>
      <SettingsGroup title={voice.soundboard.tabPersonal}>
        <PersonalSoundsSection />
      </SettingsGroup>
      <SettingsGroup title={voice.micTestTitle} description={voice.micTestDescription}>
        <ScopedVoiceMicTestPanel />
      </SettingsGroup>
      <SettingsGroup>
        <HelpRelaySwitch />
        <NativeCaptureSwitch />
        <ControlGlowSwitch />
      </SettingsGroup>
      {/* Mute and deafen keys need a keyboard: a phone has none to bind (#30). */}
      {!isMobileRuntime() && <SettingsKeyboardGroup />}
    </SettingsPage>
  );
}
