import { useI18n } from "../../i18n/I18nProvider";
import { languageOptions } from "../../i18n/languageOptions";
import type { LocalePreference } from "../../i18n/localePreference";
import { HubRadioGroup } from "../../shared/ui/primitive/HubRadioGroup";
import { SettingsGroup, SettingsPage } from "./SettingsPage";

/**
 * Lets the user pin the UI language on this device, or follow the OS
 * ("System default"). `supportedLocales` is the only list: adding a catalog
 * adds its row here.
 */
export function SettingsLanguageSection() {
  const { messages, preference, systemLocale, setPreference } = useI18n();
  const text = messages.settings;
  const languages = languageOptions(text);

  return (
    <SettingsPage
      titleId="settings-language-title"
      title={text.languageSectionTitle}
    >
      <SettingsGroup>
        <HubRadioGroup
          legend={text.languagePickerLabel}
          value={preference}
          onValueChange={(value) => setPreference(value as LocalePreference)}
          options={[
            { value: "system", label: text.languageSystem(text.languageNames[systemLocale]) },
            ...languages.map((language) => ({
              value: language.locale,
              label: language.nativeName,
              description: language.translatedName,
            })),
          ]}
        />
      </SettingsGroup>
    </SettingsPage>
  );
}
