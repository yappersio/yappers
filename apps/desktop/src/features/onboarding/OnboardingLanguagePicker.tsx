// The compact language control on the first onboarding screen. It shows the
// device language the provider already resolved (or the language picked here,
// immediately), and saves the choice the same way Settings does. The option
// list names every language twice: its own name first, then the name in the
// current UI language under it.

import { languageOptions } from "../../i18n/languageOptions";
import { isLocale } from "../../i18n/locale";
import { useI18n } from "../../i18n/I18nProvider";
import { HubSelect } from "../../shared/ui/overlay/HubSelect";

export function OnboardingLanguagePicker() {
  const { locale, messages, setPreference } = useI18n();
  const text = messages.settings;
  const options = languageOptions(text).map((language) => ({
    value: language.locale,
    label: language.nativeName,
    description: language.translatedName,
  }));

  return (
    <div
      data-scope="onboarding"
      data-part="language"
      className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-language"
    >
      <HubSelect
        label={text.languagePickerLabel}
        labelVisibility="hidden"
        value={locale}
        onValueChange={(value) => {
          if (isLocale(value)) setPreference(value);
        }}
        options={options}
        placeholder={text.languageNames[locale]}
        size="sm"
        width="match"
      />
    </div>
  );
}
