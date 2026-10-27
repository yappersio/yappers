import { installInboxDelivery, publishInboxEvent } from "./inboxPublisher";
import { inboxCopy, inboxTitle } from "./inboxCopy";
import { deliveredNotice, playsLocalNotificationSound } from "./notificationDeliveryPolicy";
import { registeredInboxContext } from "./inboxRegistry";
import { logoNotification as inboxLogoNotice } from "../../shared/ui/brand/logoMotionSignals";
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
import { fetchScopedVoiceParticipants } from "../../features/scopedSpaces/scopedVoiceParticipantsQuery";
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
  const notifier = isMobileRuntime() ? createAndroidOsNotifier() : createOsNotifier();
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
  const engine = createNotificationEngine({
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
    notifier,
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
  let recent: number[] = [];
  return {
    start(accountId) {
      uninstall?.();
      owner = accountId;
      recent = [];
      uninstall = installInboxDelivery((event, delivery, original) => {
        if (owner !== accountId) return;
        const preferences = notificationPreferencesStore.getState().preferences;
        if (preferences.doNotDisturb) return;
        inboxLogoNotice(accountId);
        if (delivery?.sound) sounds.play(delivery.sound);
        if (
          !preferences.desktop ||
          delivery?.toast === false ||
          (environment.windowFocused() && !environment.appLocked())
        )
          return;
        const now = environment.now();
        recent = recent.filter((at) => now - at < 5000);
        if (recent.length >= 5) return;
        recent.push(now);
        const locale = document.documentElement.lang;
        const source = event.source;
        const target =
          source.type === "channel"
            ? { kind: "channel" as const, spaceId: source.space, channelId: source.channel }
            : source.type === "direct" || source.type === "invite" || source.type === "call"
              ? { kind: "direct" as const, peerAccountId: source.peer }
              : source.type === "friend" || source.type === "buddy"
                ? { kind: "person" as const, accountId: source.peer }
                : undefined;
        const notice =
          (preferences.showContent && event.count > 1) || !original
            ? {
                title: inboxTitle(event.kind, locale, event.actor, event.count),
                body: event.context || registeredInboxContext(event.kind, locale),
                target,
              }
            : original;
        notifier.show(
          deliveredNotice(
            {
              windowFocused: environment.windowFocused(),
              open: environment.openConversation(),
              locked: environment.appLocked(),
            },
            notice,
            environment.copy(),
            isMobileRuntime(),
          ),
        );
      });
      engine.start(accountId);
    },
    stop() {
      engine.stop();
      owner = null;
      uninstall?.();
      uninstall = null;
    },
  };
}
