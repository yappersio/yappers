import { enrichInboxInvite } from "./inboxStore";
import { installInboxDelivery, publishInboxEvent } from "./inboxPublisher";
import { playsLocalNotificationSound } from "./notificationDeliveryPolicy";
import { createInboxDeliverySink } from "./inboxDeliverySink";
import { createAwayWindows } from "./awayNews";
import { newestArrivals } from "./newestArrival";
import { logoNotification as inboxLogoNotice } from "../../shared/ui/brand/logoMotionSignals";
// The notification engine on the real app (plan slice T5): the stores, bridge calls and outputs
// `createNotificationEngine` takes, wired to the desktop. The only module of the feature that
// knows the concrete singletons; `NotificationOwner` mounts what it makes.

import { getCurrentWindow } from "@tauri-apps/api/window";
import { isAndroidRuntime, isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { createAndroidOsNotifier } from "../../mobile/androidNotifications";

import { getConversationPage } from "../../bridge/backend";
import { listenForInvalidations } from "../../bridge/stateEvents";
import { scopedThreadSummary } from "../../bridge/scopedThreadsBridge";
import { conversationQueryAdapter } from "../../features/messages/ConversationQueryAdapter";
import { conversationStore } from "../../features/messages/conversationStore";
import { fetchScopedSpaceChannels } from "../../features/scopedSpaces/scopedSpaceQueries";
import { readNewestScopedMessages } from "../../features/scopedSpaces/scopedChannelMessagesQuery";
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
import { watchNotificationVisibility } from "./notificationVisibility";
import { reportAccountUnread } from "../../features/accounts/unreadReport";
import { notificationPreferencesStore } from "./notificationPreferences";
import { createNotificationSounds, soundPlayer } from "./notificationSounds";
import { chatLockCopy } from "../../features/lock/lockCopy";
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
  const notifier = isMobileRuntime()
    ? createAndroidOsNotifier()
    : createOsNotifier(environment.chatLockCopy ?? chatLockCopy);
  const sounds = {
    play: (kind: Parameters<typeof localSounds.play>[0]) => {
      if (
        playsLocalNotificationSound(kind, {
          mobile: isMobileRuntime(),
          android: isAndroidRuntime(),
          visible: document.visibilityState === "visible",
          osEnabled: notificationPreferencesStore.getState().preferences.desktop,
        })
      )
        localSounds.play(kind);
    },
  };
  let owner: string | null = null;
  // Mobile: what came while the app was hidden or closed was announced natively (m2).
  const away = isMobileRuntime() ? createAwayWindows() : null;
  let stopVisibility = away === null ? null : watchNotificationVisibility(away);
  const engine = createNotificationEngine({
    awayNews: away
      ? (createdAtMs, arrivedAtMs, runStartedAtMs) => away.isAway(createdAtMs, arrivedAtMs, runStartedAtMs)
      : undefined,
    awayArrival: away ? (target, createdAtMs) => newestArrivals.note(target, createdAtMs) : undefined,
    environment,
    preferences: notificationPreferencesStore,
    queryStore: scopedSpaceQueryStore,
    voiceStore: scopedVoiceStore,
    canonical: canonicalStore,
    conversations: conversationStore,
    listen: listenForInvalidations,
    fetchChannelMessages: (spaceId, channelId) =>
      readNewestScopedMessages(scopedSpaceQueryStore, spaceId, channelId, CHANNEL_PAGE_LIMIT),
    fetchThreadSummary: scopedThreadSummary,
    refreshChannels: (spaceId) => fetchScopedSpaceChannels(scopedSpaceQueryStore, spaceId),
    refreshConversation: (accountId, peerAccountId) =>
      conversationQueryAdapter.refreshForNotice(accountId, peerAccountId),
    fetchDirectMessages: (peerAccountId) => getConversationPage(peerAccountId, null),
    fetchVoiceParticipants: (spaceId, channelId) =>
      fetchScopedVoiceParticipants(scopedSpaceQueryStore, spaceId, channelId),
    visualNotice: logoNotification,
    unread: reportAccountUnread,
    notifier,
    enrichInvite: (id, patch) => {
      if (owner) void enrichInboxInvite(owner, id, patch);
    },
    emit: (event, delivery, notice) => {
      if (owner) publishInboxEvent(owner, event, delivery, notice ?? undefined);
    },
    // OS channels own message/request sounds once; voice presence remains a local cue.
    // On Android's screen the app's own sound plays and its notification stays quiet (#10).
    sounds,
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
  let uninstall: (() => void) | null = null;
  return {
    start(accountId) {
      if (stopVisibility === null && away !== null) {
        stopVisibility = watchNotificationVisibility(away);
      }
      uninstall?.();
      owner = accountId;
      uninstall = installInboxDelivery(
        createInboxDeliverySink({
          accountId,
          current: () => owner === accountId,
          preferences: () => notificationPreferencesStore.getState().preferences,
          visualNotice: () => inboxLogoNotice(accountId),
          locale: () => document.documentElement.lang,
          environment,
          sounds,
          notifier,
          mobile: isMobileRuntime(),
        }),
      );
      newestArrivals.reset();
      engine.start(accountId);
    },
    stop() {
      stopVisibility?.();
      stopVisibility = null;
      engine.stop();
      owner = null;
      uninstall?.();
      uninstall = null;
    },
  };
}
