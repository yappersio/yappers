import { useStore } from "zustand";
import { useI18n } from "../../i18n/I18nProvider";
import { INBOX_CATEGORIES } from "../../app/notifications/inboxRegistry";
import {
  inboxPreferencesStore,
  updateInboxPreferences,
} from "../../app/notifications/inboxPreferences";
import { inboxCopy } from "../../app/notifications/inboxCopy";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { SettingsGroup } from "./SettingsPage";
import { isIosRuntime } from "../../shared/platform/iosRuntime";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
export function InboxCategorySettings() {
  const text = inboxCopy(useI18n().locale);
  const preferences = useStore(inboxPreferencesStore, (s) => s.preferences);
  return (
    <SettingsGroup title={isMobileRuntime() ? undefined : text.categories}>
      {INBOX_CATEGORIES.map((category) => (
        <HubSwitch
          key={category}
          checked={preferences.categories[category]}
          label={text.category(category)}
          disabled={category === "security"}
          description={
            category === "security"
              ? text.always
              : category === "spaces" && isIosRuntime() && !preferences.categories.messages
                ? text.inviteBackground
                : undefined
          }
          onCheckedChange={(enabled) => updateInboxPreferences({ category, enabled })}
        />
      ))}
      <HubSwitch
        checked={preferences.reactions}
        disabled={!preferences.categories.messages}
        label={text.reactions}
        onCheckedChange={(enabled) => updateInboxPreferences({ optIn: "reactions", enabled })}
      />
      <HubSwitch
        checked={preferences.voice}
        disabled={!preferences.categories.calls}
        label={text.voice}
        onCheckedChange={(enabled) => updateInboxPreferences({ optIn: "voice", enabled })}
      />
    </SettingsGroup>
  );
}
