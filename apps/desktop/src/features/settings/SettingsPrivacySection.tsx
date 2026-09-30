import { useI18n } from "../../i18n/I18nProvider";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { AppPasswordGroups } from "../lock/AppPasswordGroups";
import { SettingsPage } from "./SettingsPage";
import { SettingsPresenceGroup } from "./SettingsPresenceGroup";

/**
 * This device's presence choices (`SettingsPresenceGroup`), its app password (`AppPasswordGroups`,
 * test round 1, T30), then the existing privacy statements as a list of info Callouts
 * (design-system 10.12.6).
 */
export function SettingsPrivacySection() {
  const { messages } = useI18n();
  const text = messages.settings;

  return (
    <SettingsPage
      titleId="settings-privacy-title"
      scope={text.scopeAccount}
      title={text.privacyTitle}
      description={text.privacyDescription}
    >
      <SettingsPresenceGroup />
      <AppPasswordGroups />
      {/* T44's "Panic and deadhand" group goes here: every trigger of it needs the app password. */}
      <div data-scope="settings-page" data-part="callout-list">
        <HubCallout tone="info" title={text.privacyRootTitle}>
          {text.privacyRoot}
        </HubCallout>
        <HubCallout tone="info" title={text.privacyRestoreTitle}>
          {text.privacyRestore}
        </HubCallout>
        <HubCallout tone="info" title={text.privacyRelationshipTitle}>
          {text.privacyRelationship}
        </HubCallout>
      </div>
    </SettingsPage>
  );
}
