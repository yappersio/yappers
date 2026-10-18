import { useSyncExternalStore } from "react";
import { notificationLevelsStore } from "../app/notifications/notificationLevels";
import { notificationPreferencesStore } from "../app/notifications/notificationPreferences";
import { badgeLabel, spaceNotificationCount } from "../features/groups/chatModel";
import { setChatMode, useChatPreferences } from "../features/groups/chatPreferences";
import { useGroups } from "../features/groups/groupData";
import { useGroupsCopy } from "../features/groups/groupsCopy";
import { useI18n } from "../i18n/I18nProvider";
import { HubSwitch } from "../shared/ui/primitive/HubSwitch";

/** The phone's one mode setting: the Spaces tab on (Space mode) or off (lite: chats and groups only). */
export function MobileChatModeRow({ accountId }: { accountId: string }) {
  const copy = useGroupsCopy(), { localeTag } = useI18n();
  const lite = useChatPreferences(accountId).mode === "lite";
  const data = useGroups(accountId);
  const notices = useSyncExternalStore(notificationPreferencesStore.subscribe, () => notificationPreferencesStore.getState().preferences);
  const levels = useSyncExternalStore(notificationLevelsStore.subscribe, () => notificationLevelsStore.getState().levels);
  // Space notifications still arrive in lite; their count shows here, where Spaces turn back on.
  const badge = lite ? badgeLabel(spaceNotificationCount(data.spaces, notices, levels, data.spacesComplete), localeTag) : null;
  return <section className="mobile-settings-mode">
    <HubSwitch checked={!lite} onCheckedChange={on => setChatMode(accountId, on ? "spaces" : "lite")}
      label={<>{copy.spacesTab}{badge !== null && <><span className="mobile-settings-mode-badge" aria-hidden="true">{badge}</span>
        <span className="hub-visually-hidden">{`${copy.unread}: ${badge}`}</span></>}</>}
      description={copy.spacesTabHint} />
  </section>;
}
