import { SettingsConnectionPrivacyGroup } from "./SettingsConnectionPrivacyGroup";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { Ban, ChevronRight } from "lucide-react";

import { useI18n } from "../../i18n/I18nProvider";
import { DeadhandGroups } from "../deadhand/DeadhandGroups";
import { AppPasswordGroups } from "../lock/AppPasswordGroups";
import { ChatLockResetGroup } from "../chatLock/ChatLockResetGroup";
import { SettingsLinkPreviewsGroup } from "./SettingsLinkPreviewsGroup";
import { SettingsGroup, SettingsPage, SettingsTabs } from "./SettingsPage";
import { RecoveryWordsRow } from "./RecoveryWordsRow";
import { SettingsAccountBackupGroup } from "./SettingsAccountBackupGroup";
import { SettingsFriendRequestsGroup } from "./SettingsFriendRequestsGroup";
import { SettingsPokesGroup } from "./SettingsPokesGroup";
import { SettingsPresenceGroup } from "./SettingsPresenceGroup";
import { SettingsReceiptsGroup } from "./SettingsReceiptsGroup";

/**
 * This device's presence choices (`SettingsPresenceGroup`), read receipts
 * (`SettingsReceiptsGroup`), who may send friend requests
 * (`SettingsFriendRequestsGroup`, backlog item 7h), what a message's links can do
 * (`SettingsLinkPreviewsGroup`, test round 1, T6 and T16), its app password (`AppPasswordGroups`,
 * test round 1, T30), the panic and deadhand triggers that need that password (`DeadhandGroups`,
 * test round 1, T44; on phones without the panic shortcut, #30). The recovery words are its last
 * item, under every tab, behind the same password confirmation as before.
 */
export function SettingsPrivacySection({ accountId, onOpenBlocked }: { accountId: string; onOpenBlocked?(): void }) {
  const { messages } = useI18n();
  const text = messages.settings;

  return (
    <SettingsPage
      titleId="settings-privacy-title"
      title={text.privacyTitle}
    >
      <SettingsTabs
        label={text.privacyTitle}
        tabs={[
          {
            id: "general",
            label: text.tabGeneral,
            content: (
              <>
                <SettingsConnectionPrivacyGroup />
                <SettingsPresenceGroup />
                <SettingsPokesGroup />
                <SettingsReceiptsGroup />
                <SettingsFriendRequestsGroup />
                {onOpenBlocked && <HubButton variant="ghost" data-settings-action="blocked" icon={<Ban size={18} />} trailing={<ChevronRight size={18} />} onClick={onOpenBlocked}>
                  {text.blockedPeople}
                </HubButton>}
              </>
            ),
          },
          { id: "previews", label: text.tabPreviews, content: <SettingsLinkPreviewsGroup accountId={accountId} /> },
          {
            id: "security",
            label: text.tabLockBackup,
            content: (
              <>
                <AppPasswordGroups />
                <ChatLockResetGroup />
                <SettingsAccountBackupGroup accountId={accountId} />
                <DeadhandGroups />
              </>
            ),
          },
        ]}
      />
      <SettingsGroup>
        <RecoveryWordsRow key={accountId} accountId={accountId} />
      </SettingsGroup>
    </SettingsPage>
  );
}
