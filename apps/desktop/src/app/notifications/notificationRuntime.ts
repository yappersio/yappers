// The notification engine on the real app (plan slice T5): the stores, bridge calls and outputs
// `createNotificationEngine` takes, wired to the desktop. The only module of the feature that
// knows the concrete singletons; `NotificationOwner` mounts what it makes.

import { getCurrentWindow } from "@tauri-apps/api/window";
import { isAndroidRuntime, isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { createAndroidOsNotifier } from "../../mobile/androidNotifications";

import { scopedChannelMessages } from "../../bridge/scopedMessagesBridge";
import { listenForInvalidations } from "../../bridge/stateEvents";
import { conversationQueryAdapter } from "../../features/messages/ConversationQueryAdapter";
import { conversationStore } from "../../features/messages/conversationStore";
import { fetchScopedSpaceChannels } from "../../features/scopedSpaces/scopedSpaceQueries";
import { scopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import {
  fetchScopedVoiceParticipants,
} from "../../features/scopedSpaces/scopedVoiceParticipantsQuery";
import { scopedVoiceStore } from "../../features/scopedSpaces/scopedVoiceStore";
import { logoNotification } from "../../shared/ui/brand/logoMotionSignals";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { badgeIcon } from "./badgeIcon";
import { CHANNEL_PAGE_LIMIT } from "./channelMessages";
import { createNotificationEngine, type NotificationEngine } from "./notificationEngine";
import { notificationPreferencesStore } from "./notificationPreferences";
import { createNotificationSounds, soundPlayer } from "./notificationSounds";
import { createOsNotifier } from "./osNotifier";
import { createTaskbarBadge, usesOverlayIcon, type BadgeTarget } from "./taskbarBadge";
import type { NotificationEnvironment } from "./watcherContext";

function nativeWindow(): BadgeTarget | null {
  try {
    return getCurrentWindow();
  } catch {
    return null;
  }
}

export function createDesktopNotificationEngine(
  environment: NotificationEnvironment,
): NotificationEngine {
  const localSounds = createNotificationSounds({
    player: soundPlayer,
    volume: () => notificationPreferencesStore.getState().preferences.volume,
    experience: () => appliedAppearanceStore.getState().effective.experience,
    now: () => Date.now(),
  });
  return createNotificationEngine({
    environment,
    preferences: notificationPreferencesStore,
    queryStore: scopedSpaceQueryStore,
    voiceStore: scopedVoiceStore,
    canonical: canonicalStore,
    conversations: conversationStore,
    listen: listenForInvalidations,
    fetchChannelMessages: async (spaceId, channelId) =>
      (await scopedChannelMessages(spaceId, channelId, null, CHANNEL_PAGE_LIMIT)).messages,
    refreshChannels: (spaceId) => fetchScopedSpaceChannels(scopedSpaceQueryStore, spaceId),
    refreshConversation: (accountId, peerAccountId) =>
      conversationQueryAdapter.refreshForNotice(accountId, peerAccountId),
    fetchVoiceParticipants: (spaceId, channelId) =>
      fetchScopedVoiceParticipants(scopedSpaceQueryStore, spaceId, channelId),
    visualNotice: logoNotification,
    notifier: isMobileRuntime() ? createAndroidOsNotifier() : createOsNotifier(),
    // OS channels own message/request sounds once; voice presence remains a local cue.
    // On Android's screen the app's own sound plays and its notification stays quiet (#10).
    sounds: isMobileRuntime() ? { play: (kind) => {
      if (kind === "voiceJoin" || kind === "voiceLeave" || !notificationPreferencesStore.getState().preferences.desktop ||
        (isAndroidRuntime() && document.visibilityState === "visible")) localSounds.play(kind);
    } } : localSounds,
    badge: createTaskbarBadge({
      overlay: usesOverlayIcon(navigator.userAgent),
      target: nativeWindow,
      icon: badgeIcon,
      schedule: (run, ms) => {
        const timer = window.setTimeout(run, ms);
        return () => window.clearTimeout(timer);
      },
    }),
  });
}
