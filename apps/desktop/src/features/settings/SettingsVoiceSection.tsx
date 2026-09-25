import { useI18n } from "../../i18n/I18nProvider";
import { ScopedVoiceSettings } from "../scopedSpaces/ScopedVoiceSettings";

/** The settings page's own voice section (plan slice V9): the same device and push-to-talk controls the voice panel's gear opens, kept on this device. */
export function SettingsVoiceSection() {
  const { messages } = useI18n();
  return (
    <section className="settings-section" aria-labelledby="settings-voice-title">
      <header>
        <span className="settings-scope">{messages.settings.scopeDevice}</span>
        <h2 id="settings-voice-title">{messages.settings.voiceTitle}</h2>
        <p>{messages.settings.voiceDescription}</p>
      </header>
      <ScopedVoiceSettings />
    </section>
  );
}
