// The "Notifications" entry of a Space's menus, in the switcher's context menu and the Space
// header's (P-PRESENCE-SCALE section 4, test round 2026-11-05 #44): a timed mute (15 minutes to
// "until I turn it back on", with the time left while muted), then All messages, Only mentions or
// Nothing, for this device (`notificationLevels.ts`). Nothing mutes the Space: no notification or
// sound, and nothing on the badge on the app icon.

import { Bell, BellOff } from "lucide-react";

import type { HubMenuSubmenu } from "../../shared/ui/primitive/menuModel";
import { remainingParts } from "./muteUntil";
import { spaceMuteEntries, spaceMuteState, type MuteMenuText } from "./muteMenu";
import {
  NOTIFICATION_LEVELS,
  notificationLevelsStore,
  setSpaceNotificationLevel,
  spaceNotificationLevel,
  type NotificationLevel,
} from "./notificationLevels";
import { notificationPreferencesStore } from "./notificationPreferences";

export function spaceNotificationsMenuEntry(
  spaceId: string,
  text: {
    spaceNotifications: string;
    notificationLevel(level: NotificationLevel): string;
    mute: MuteMenuText;
  },
): HubMenuSubmenu {
  const preferences = notificationPreferencesStore.getState().preferences;
  const level = spaceNotificationLevel(preferences, notificationLevelsStore.getState(), spaceId);
  const mute = spaceMuteState(preferences, spaceId, Date.now());
  return {
    kind: "submenu",
    id: "notifications",
    label: mute.muted
      ? text.mute.status(mute.remainingMs === null ? null : remainingParts(mute.remainingMs))
      : text.spaceNotifications,
    icon: mute.muted ? <BellOff size={14} aria-hidden="true" /> : <Bell size={14} aria-hidden="true" />,
    items: [
      ...spaceMuteEntries(spaceId, text.mute, preferences),
      { kind: "separator", id: "notification-level-separator" },
      {
        kind: "radio-group",
        id: "notification-level",
        label: text.spaceNotifications,
        value: level,
        items: NOTIFICATION_LEVELS.map((value) => ({ value, label: text.notificationLevel(value) })),
        onValueChange: (value) => {
          const chosen = NOTIFICATION_LEVELS.find((candidate) => candidate === value);
          if (chosen !== undefined) setSpaceNotificationLevel(spaceId, chosen);
        },
      },
    ],
  };
}
