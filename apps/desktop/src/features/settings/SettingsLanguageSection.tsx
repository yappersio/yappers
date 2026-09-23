import { useI18n } from "../../i18n/I18nProvider";
import type { Locale } from "../../i18n/locale";

const CHOOSABLE_LOCALES: readonly Locale[] = ["en", "tr"];

/**
 * Lets the user pin the UI language on this device, or follow the OS
 * ("System default"). Replaces the old static "English is the only
 * bundled language" notice now that a second catalog (Turkish) ships.
 */
export function SettingsLanguageSection() {
  const { messages, preference, systemLocale, setPreference } = useI18n();

  return (
    <section
      className="settings-section"
      aria-labelledby="settings-language-title"
    >
      <header>
        <span className="settings-scope">{messages.settings.scopeDevice}</span>
        <h2 id="settings-language-title">
          {messages.settings.languageSectionTitle}
        </h2>
        <p>{messages.settings.languageDescription}</p>
      </header>
      <fieldset className="settings-language-options">
        <legend className="hub-visually-hidden">
          {messages.settings.languagePickerLabel}
        </legend>
        <LanguageOption
          label={messages.settings.languageSystem(
            messages.settings.languageNames[systemLocale],
          )}
          checked={preference === "system"}
          onSelect={() => setPreference("system")}
        />
        {CHOOSABLE_LOCALES.map((locale) => (
          <LanguageOption
            key={locale}
            label={messages.settings.languageNames[locale]}
            checked={preference === locale}
            onSelect={() => setPreference(locale)}
          />
        ))}
      </fieldset>
      <p className="settings-capability-note">
        {messages.settings.languageAppliesImmediately}
      </p>
    </section>
  );
}

function LanguageOption({
  label,
  checked,
  onSelect,
}: {
  label: string;
  checked: boolean;
  onSelect: () => void;
}) {
  return (
    <label className="settings-language-option">
      <input
        type="radio"
        name="settings-language-preference"
        checked={checked}
        onChange={onSelect}
      />
      {label}
    </label>
  );
}
