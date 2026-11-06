// The timed-mute entries of the Space, channel and chat menus (test round 2026-11-05 #44): while
// nothing is muted a "Mute" submenu offers 15 minutes, 1 hour, 8 hours, 24 hours and "until I turn
// it back on"; while muted the menu shows the time left and offers "Unmute". Device-local, like
// every notification preference (`notificationPreferences.ts`, `muteUntil.ts`).

import { Bell, BellOff } from "lucide-react";

import type { ChatKey } from "../../features/groups/chatModel";
import { updateChatPreferences, useChatPreferences } from "../../features/groups/chatPreferences";
import type { HubMenuEntry } from "../../shared/ui/primitive/menuModel";
import {
  MUTE_DURATIONS,
  channelMuteUntilKey,
  chatMuteKey,
  muteEndsAt,
  muteRemainingMs,
  remainingParts,
  spaceMuteKey,
  type MuteDuration,
  type RemainingUnit,
} from "./muteUntil";
import {
  channelMuteKey,
  isChannelMuted,
  isChatMutedTimed,
  isSpaceMuted,
  notificationPreferencesStore,
  useNotificationPreferences,
  type NotificationPreferences,
} from "./notificationPreferences";

export interface MuteMenuText {
  mute: string;
  unmute: string;
  duration(duration: MuteDuration): string;
  status(remaining: { unit: RemainingUnit; amount: number } | null): string;
}

/** The mute rows of a menu, from the mute's state: its remaining time, or none when not muted. */
function muteEntries(
  id: string,
  text: MuteMenuText,
  state: { muted: boolean; remainingMs: number | null },
  actions: { mute(duration: MuteDuration): void; unmute(): void },
  /** Whether a row of its own tells the time left (a menu whose entry already shows it skips it). */
  statusRow = true,
): HubMenuEntry[] {
  if (state.muted) {
    return [
      ...(statusRow
        ? [
            {
              id: `${id}-status`,
              label: text.status(state.remainingMs === null ? null : remainingParts(state.remainingMs)),
              icon: <BellOff size={14} aria-hidden="true" />,
              disabled: true,
              onSelect: () => undefined,
            },
          ]
        : []),
      {
        id: `${id}-unmute`,
        label: text.unmute,
        icon: <Bell size={14} aria-hidden="true" />,
        onSelect: actions.unmute,
      },
    ];
  }
  return [
    {
      kind: "submenu",
      id: `${id}-mute`,
      label: text.mute,
      icon: <BellOff size={14} aria-hidden="true" />,
      items: MUTE_DURATIONS.map((duration) => ({
        id: `${id}-mute-${duration}`,
        label: text.duration(duration),
        onSelect: () => actions.mute(duration),
      })),
    },
  ];
}

export function muteSpaceFor(spaceId: string, duration: MuteDuration): void {
  const endsAt = muteEndsAt(duration, Date.now());
  notificationPreferencesStore
    .getState()
    .setSpaceMuted(spaceId, true, endsAt === null ? undefined : endsAt);
}

/** The Space's mute state and the label of its top menu entry: the time left while it is muted. */
export function spaceMuteState(
  preferences: NotificationPreferences,
  spaceId: string,
  now: number,
): { muted: boolean; remainingMs: number | null } {
  return {
    muted: isSpaceMuted(preferences, spaceId, now),
    remainingMs: muteRemainingMs(preferences.mutedUntil, spaceMuteKey(spaceId), now),
  };
}

export function spaceMuteEntries(
  spaceId: string,
  text: MuteMenuText,
  preferences: NotificationPreferences,
): HubMenuEntry[] {
  return muteEntries(
    "space",
    text,
    spaceMuteState(preferences, spaceId, Date.now()),
    {
      mute: (duration) => muteSpaceFor(spaceId, duration),
      unmute: () => notificationPreferencesStore.getState().setSpaceMuted(spaceId, false),
    },
    false,
  );
}

/** The channel menu's mute rows; `text.mute` and `text.unmute` carry the channel wording. */
export function channelMuteEntries(
  spaceId: string,
  channelId: string,
  text: MuteMenuText,
  preferences: NotificationPreferences,
): HubMenuEntry[] {
  const now = Date.now();
  const store = notificationPreferencesStore.getState();
  return muteEntries(
    "channel",
    text,
    {
      muted: isChannelMuted(preferences, spaceId, channelId, now),
      remainingMs: muteRemainingMs(
        preferences.mutedUntil,
        channelMuteUntilKey(channelMuteKey(spaceId, channelId)),
        now,
      ),
    },
    {
      mute: (duration) => {
        const endsAt = muteEndsAt(duration, Date.now());
        store.setChannelMuted(spaceId, channelId, true, endsAt === null ? undefined : endsAt);
      },
      unmute: () => store.setChannelMuted(spaceId, channelId, false),
    },
  );
}

/** Whether a chat (`dm:<peer>` or `group:<id>`) is muted, for good or for a while. */
export function chatMuted(
  preferences: NotificationPreferences,
  muted: readonly string[],
  chatKey: string,
): boolean {
  return muted.includes(chatKey) || isChatMutedTimed(preferences, chatKey);
}

/** Sets a chat's mute; a group chat also mutes the group's Space, which its watchers read. */
export function muteChatFor(accountId: string, chatKey: ChatKey, duration: MuteDuration): void {
  const endsAt = muteEndsAt(duration, Date.now());
  const store = notificationPreferencesStore.getState();
  updateChatPreferences(accountId, (prefs) => {
    const rest = prefs.muted.filter((key) => key !== chatKey);
    return { ...prefs, muted: endsAt === null && rest.length < 512 ? [...rest, chatKey] : rest };
  });
  store.setChatMutedUntil(chatKey, endsAt);
  if (chatKey.startsWith("group:")) {
    store.setSpaceMuted(chatKey.slice("group:".length), true, endsAt === null ? undefined : endsAt);
  }
}

export function unmuteChat(accountId: string, chatKey: ChatKey): void {
  const store = notificationPreferencesStore.getState();
  updateChatPreferences(accountId, (prefs) => ({
    ...prefs,
    muted: prefs.muted.filter((key) => key !== chatKey),
  }));
  store.setChatMutedUntil(chatKey, null);
  if (chatKey.startsWith("group:")) store.setSpaceMuted(chatKey.slice("group:".length), false);
}

/** A direct chat's mute rows, with the chat wording and its own mute lists read live. */
export function useChatMuteEntries(
  accountId: string,
  chatKey: ChatKey,
  text: MuteMenuText & { muteChat: string; unmuteChat: string },
): HubMenuEntry[] {
  const preferences = useNotificationPreferences((state) => state.preferences);
  const chats = useChatPreferences(accountId);
  return chatMuteEntries(
    accountId,
    chatKey,
    { ...text, mute: text.muteChat, unmute: text.unmuteChat },
    preferences,
    chats.muted,
  );
}

export function chatMuteEntries(
  accountId: string,
  chatKey: ChatKey,
  text: MuteMenuText,
  preferences: NotificationPreferences,
  muted: readonly string[],
): HubMenuEntry[] {
  return muteEntries(
    "chat",
    text,
    {
      muted: chatMuted(preferences, muted, chatKey),
      remainingMs: muteRemainingMs(preferences.mutedUntil, chatMuteKey(chatKey), Date.now()),
    },
    {
      mute: (duration) => muteChatFor(accountId, chatKey, duration),
      unmute: () => unmuteChat(accountId, chatKey),
    },
  );
}
