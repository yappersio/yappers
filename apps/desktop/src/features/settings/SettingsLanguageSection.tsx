import { useI18n } from "../../i18n/I18nProvider";
import type { Locale } from "../../i18n/locale";
import type { LocalePreference } from "../../i18n/localePreference";
import { HubRadioGroup } from "../../shared/ui/primitive/HubRadioGroup";
import { SettingsGroup, SettingsPage } from "./SettingsPage";

const CHOOSABLE_LOCALES: readonly Locale[] = ["en", "tr"];

/**
 * Lets the user pin the UI language on this device, or follow the OS
 * ("System default"). Replaces the old static "English is the only
 * bundled language" notice now that a second catalog (Turkish) ships.
 */
export function SettingsLanguageSection() {
  const { messages, preference, systemLocale, setPreference } = useI18n();
  const text = messages.settings;

  return (
    <SettingsPage
      titleId="settings-language-title"
      scope={text.scopeDevice}
      title={text.languageSectionTitle}
      description={text.languageDescription}
    >
      <SettingsGroup description={text.languageAppliesImmediately}>
        <HubRadioGroup
          legend={text.languagePickerLabel}
          value={preference}
          onValueChange={(value) => setPreference(value as LocalePreference)}
          options={[
            { value: "system", label: text.languageSystem(text.languageNames[systemLocale]) },
            ...CHOOSABLE_LOCALES.map((locale) => ({
              value: locale,
              label: text.languageNames[locale],
            })),
          ]}
        />
      </SettingsGroup>
    </SettingsPage>
  );
}
