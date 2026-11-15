import { activateInbox, flushInboxWrites } from "./inboxStore";
import { refreshInboxSources, startInboxSources } from "./inboxSources";
import { InboxCentre } from "./InboxCentre";
import { noteOldDataReminder } from "../../features/settings/oldDataReminder";
import { BackupBuddyFlow } from "../../features/backup/BackupBuddyFlow";
import { BackupBuddyNudge } from "../../features/backup/BackupBuddyNudge";
import { activateBackupBuddies } from "../../features/backup/backupBuddyStore";
// The shell-level owner of the notifications (plan slice T5), mounted by `DesktopShell` so they
// work on every route and while the window sits in the background or the tray. One engine per
// account: started when the account is active, ended when it leaves. The engine is not React; this
// component only hands it what React owns -- the wording of the current language and the
// conversation the router shows -- through refs it reads when it needs them, follows the app lock
// (test round 1, T30; locked until the first status says otherwise, so nothing tells content
// before the lock is known), opens the conversation of a system notification the person clicks
// (test round 1, T5 follow-up; a click the desktop hears is checked again before it moves the
// window anywhere), and readies the audio on the first key or pointer press (browsers start audio
// only after the user has touched the page). It renders nothing.

import { useEffect, useMemo, useRef } from "react";
import { useLocation } from "react-router";
import { isTauri } from "@tauri-apps/api/core";

import { followAppLock } from "../../bridge/appLockBridge";
import { chatLockRouteChanged, startChatLockRuntime } from "../../features/chatLock/chatLockRuntime";
import { followNotificationClicks } from "../../bridge/notificationBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { parseNoticeTarget } from "./noticeTarget";
import { createDesktopNotificationEngine } from "./notificationRuntime";
import { installAudioPriming, soundPlayer } from "./notificationSounds";
import { openConversationOf } from "./openConversation";
import { useNoticeTargetOpener } from "./useNoticeTargetOpener";
import { windowAttention } from "./windowAttention";
import { scopedUpdateSessionPriorities } from "../../bridge/scopedSessionPriorityBridge";
import { matchesSessionIdentity } from "../../bridge/sessionBinding";
import { currentSessions } from "../../state/session/currentSession";
import { deviceRevocationState } from "../../features/devices/deviceRevocationState";
import { createNotificationPriorityOwner } from "./notificationPriorityOwner";
import { notificationLevelsStore } from "./notificationLevels";
import { notificationPreferencesStore } from "./notificationPreferences";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import {
  startAndroidNotifications,
  syncAndroidNotifications,
} from "../../mobile/androidNotifications";
import type { BackgroundCopy } from "../../mobile/backgroundNotifyPolicy";
import type { MessageCatalog } from "../../i18n/types";

/** The wording Rust fills while the webview is paused (#3), as templates. */
function backgroundCopy(
  notifications: MessageCatalog["notifications"],
  calls: MessageCatalog["calls"],
  chatLock: MessageCatalog["chatLock"],
): BackgroundCopy {
  const { toast } = notifications;
  return {
    newMessage: toast.newMessage,
    newMention: toast.newMention,
    newMessages: toast.newMessages("{count}"),
    summaryBody: toast.summaryBody("{count}", "{text}"),
    channelTitle: toast.channelTitle("{space}", "{channel}"),
    channelOnlyTitle: toast.channelOnlyTitle("{channel}"),
    channelBody: toast.channelBody("{sender}", "{text}"),
    mentionBody: toast.mentionBody("{sender}", "{text}"),
    callTitle: calls.notificationTitle("{name}"),
    callTitleHidden: calls.notificationTitleHidden,
    callVideoTitle: calls.notificationVideoTitle("{name}"),
    callVideoTitleHidden: calls.incomingVideoCall,
    callBody: calls.notificationBody,
    lockedTitle: toast.lockedTitle,
    lockedBody: toast.lockedBody,
    noticeOne: chatLock.noticeOne,
    noticeMany: chatLock.noticeMany,
    untitledGroup: toast.untitledGroup,
    transferChannel: notifications.mobileTransferChannel,
    transferTitle: notifications.mobileTransferTitle,
    transferBody: notifications.mobileTransferBody("{count}"),
  };
}

export function NotificationOwner({ accountId }: { accountId: string }) {
  const { messages } = useI18n();
  const { pathname } = useLocation();
  const latest = useRef({
    copy: messages.notifications.toast,
    chatLock: messages.chatLock,
    pathname,
    accountId,
  });
  latest.current = {
    copy: messages.notifications.toast,
    chatLock: messages.chatLock,
    pathname,
    accountId,
  };
  const locked = useRef(true);
  const openTarget = useNoticeTargetOpener(accountId, locked);
  const mobileCopy = useRef(messages.notifications);
  mobileCopy.current = messages.notifications;
  const callCopy = useRef(messages.calls);
  callCopy.current = messages.calls;
  const chatLockCopy = useRef(messages.chatLock);
  chatLockCopy.current = messages.chatLock;
  const openTargetRef = useRef(openTarget);
  openTargetRef.current = openTarget;

  const engine = useMemo(
    () =>
      createDesktopNotificationEngine({
        now: () => Date.now(),
        windowFocused: () => windowAttention.attended(),
        openConversation: () => openConversationOf(latest.current.pathname),
        pathname: () => latest.current.pathname,
        appLocked: () => locked.current,
        onWindowShown: (handler) => {
          const onVisibility = () => {
            if (document.visibilityState === "visible") handler();
          };
          document.addEventListener("visibilitychange", onVisibility);
          return () => document.removeEventListener("visibilitychange", onVisibility);
        },
        copy: () => latest.current.copy,
        chatLockCopy: () => latest.current.chatLock,
      }),
    [],
  );

  const priority = useMemo(
    () =>
      createNotificationPriorityOwner({
        binding() {
          if (!isTauri() || (import.meta.env.DEV && import.meta.env.VITE_HUB_PREVIEW === "1"))
            return null;
          const session = currentSessions.getSnapshot();
          const native = deviceRevocationState.getSnapshot();
          if (
            session === null ||
            !session.current() ||
            session.accountId !== latest.current.accountId ||
            native === null ||
            native.revoked ||
            !matchesSessionIdentity(native, session)
          )
            return null;
          return {
            accountId: native.accountId,
            localDeviceId: native.localDeviceId,
            localDeviceGeneration: native.localDeviceGeneration,
            sessionId: native.sessionId,
            networkGeneration: native.networkGeneration,
          };
        },
        subscribeBinding(changed) {
          const session = currentSessions.subscribe(changed);
          const native = deviceRevocationState.subscribe(changed);
          return () => {
            session();
            native();
          };
        },
        levels: notificationLevelsStore,
        preferences: notificationPreferencesStore,
        send: scopedUpdateSessionPriorities,
      }),
    [],
  );

  useEffect(
    () =>
      followAppLock((status) => {
        locked.current = status.locked;
        refreshInboxSources();
        if (isMobileRuntime()) syncAndroidNotifications();
      }),
    [],
  );

  useEffect(() => startChatLockRuntime(accountId), [accountId]);
  useEffect(() => chatLockRouteChanged(pathname), [pathname]);

  useEffect(
    () =>
      followNotificationClicks((text) => {
        const target = parseNoticeTarget(text);
        if (target !== null) openTarget(target);
      }),
    [openTarget],
  );

  useEffect(() => {
    let alive = true;
    let stop: (() => void) | null = null;
    const startedAt = Date.now();
    activateBackupBuddies(accountId);
    void activateInbox(accountId).then(() => {
      if (alive)
        stop = startInboxSources(
          accountId,
          () => ({
            pathname: latest.current.pathname,
            attended: windowAttention.attended() && !locked.current,
          }),
          startedAt,
        );
      if (alive) void noteOldDataReminder(accountId).catch(() => undefined);
    });
    return () => {
      alive = false;
      stop?.();
      activateBackupBuddies(null);
      void activateInbox(null);
    };
  }, [accountId]);
  useEffect(() => {
    refreshInboxSources();
  }, [pathname]);

  useEffect(() => {
    const flush = () => {
      void flushInboxWrites();
    };
    const hidden = () => {
      if (document.visibilityState === "hidden") flush();
    };
    window.addEventListener("pagehide", flush);
    document.addEventListener("visibilitychange", hidden);
    return () => {
      window.removeEventListener("pagehide", flush);
      document.removeEventListener("visibilitychange", hidden);
      flush();
    };
  }, []);

  useEffect(() => {
    engine.start(accountId);
    priority.start();
    return () => {
      priority.stop();
      engine.stop();
    };
  }, [accountId, engine, priority]);

  useEffect(() => installAudioPriming(document, () => soundPlayer.prime()), []);

  useEffect(() => {
    if (!isMobileRuntime()) return;
    return startAndroidNotifications(
      accountId,
      () => locked.current,
      () => ({
        genericTitle: mobileCopy.current.toast.lockedTitle,
        genericBody: mobileCopy.current.toast.lockedBody,
        hiddenBody: mobileCopy.current.mobileHiddenBody,
        channelName: mobileCopy.current.mobileChannelName,
        silentChannelName: mobileCopy.current.mobileSilentChannelName,
        callChannelName: mobileCopy.current.mobileCallChannelName,
        background: backgroundCopy(mobileCopy.current, callCopy.current, chatLockCopy.current),
      }),
      (target) => openTargetRef.current(target),
    );
  }, [accountId]);
  useEffect(() => {
    if (isMobileRuntime()) syncAndroidNotifications();
  }, [messages.notifications, messages.calls]);

  return (
    <>
      <InboxCentre key={`inbox:${accountId}`} accountId={accountId} />
      <BackupBuddyFlow key={`buddy:${accountId}`} accountId={accountId} />
      <BackupBuddyNudge accountId={accountId} />
    </>
  );
}
