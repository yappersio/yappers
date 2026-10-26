import { SettingsConnectionPrivacyGroup } from "./SettingsConnectionPrivacyGroup";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { Ban, ChevronRight, Globe, KeyRound, RotateCcw, Users } from "lucide-react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { DeadhandGroups } from "../deadhand/DeadhandGroups";
import { AppPasswordGroups } from "../lock/AppPasswordGroups";
import { SettingsLinkPreviewsGroup } from "./SettingsLinkPreviewsGroup";
import { SettingsPage } from "./SettingsPage";
import { SettingsAccountBackupGroup } from "./SettingsAccountBackupGroup";
import { SettingsFriendRequestsGroup } from "./SettingsFriendRequestsGroup";
import { SettingsPresenceGroup } from "./SettingsPresenceGroup";

/**
 * This device's presence choices (`SettingsPresenceGroup`), who may send friend requests
 * (`SettingsFriendRequestsGroup`, backlog item 7h), what a message's links can do
 * (`SettingsLinkPreviewsGroup`, test round 1, T6 and T16), its app password (`AppPasswordGroups`,
 * test round 1, T30), the panic and deadhand triggers that need that password (`DeadhandGroups`,
 * test round 1, T44; on phones without the panic shortcut, #30), then the existing privacy statements as a list of info Callouts
 * (design-system 10.12.6).
 */
export function SettingsPrivacySection({ accountId, onOpenBlocked }: { accountId: string; onOpenBlocked?(): void }) {
  const { messages } = useI18n();
  const text = messages.settings;

  return (
    <SettingsPage
      titleId="settings-privacy-title"
      scope={text.scopeAccount}
      title={text.privacyTitle}
    >
      {onOpenBlocked && <HubButton variant="quiet" className="settings-blocked-link" icon={<Ban size={18} />} trailing={<ChevronRight size={18} />} onClick={onOpenBlocked}>
        {text.blockedPeople}
      </HubButton>}
      <SettingsConnectionPrivacyGroup />
      <SettingsPresenceGroup />
      <SettingsFriendRequestsGroup />
      <SettingsLinkPreviewsGroup accountId={accountId} />
      <AppPasswordGroups />
      <SettingsAccountBackupGroup accountId={accountId} />
      <DeadhandGroups />
      <div data-scope="settings-page" data-part="callout-list"
        className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-callout-list"
      >
        <HubCallout tone="info" icon={<Globe size={17} />} title={text.privacyAddressTitle}>
          {text.privacyAddress}
        </HubCallout>
        <HubCallout tone="info" icon={<KeyRound size={17} />} title={text.privacyRootTitle}>
          {text.privacyRoot}
        </HubCallout>
        <HubCallout tone="info" icon={<RotateCcw size={17} />} title={text.privacyRestoreTitle}>
          {text.privacyRestore}
        </HubCallout>
        <HubCallout tone="info" icon={<Users size={17} />} title={text.privacyRelationshipTitle}>
          {text.privacyRelationship}
        </HubCallout>
      </div>
    </SettingsPage>
  );
}
