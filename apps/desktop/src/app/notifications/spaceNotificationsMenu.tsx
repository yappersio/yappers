// The "Notifications" entry of a Space's context menu in the switcher (P-PRESENCE-SCALE section 4):
// All messages, Only mentions or Nothing, for this device (`notificationLevels.ts`). Nothing mutes
// the Space: no notification or sound, and nothing on the badge on the app icon.

import { Bell } from "lucide-react";

import type { HubMenuSubmenu } from "../../shared/ui/primitive/menuModel";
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
  text: { spaceNotifications: string; notificationLevel(level: NotificationLevel): string },
): HubMenuSubmenu {
  const level = spaceNotificationLevel(
    notificationPreferencesStore.getState().preferences,
    notificationLevelsStore.getState(),
    spaceId,
  );
  return {
    kind: "submenu",
    id: "notifications",
    label: text.spaceNotifications,
    icon: <Bell size={14} aria-hidden="true" />,
    items: [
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
