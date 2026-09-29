// The shell-level owner of the notifications (plan slice T5), mounted by `DesktopShell` so they
// work on every route and while the window sits in the background or the tray. One engine per
// account: started when the account is active, ended when it leaves. The engine is not React; this
// component only hands it what React owns -- the wording of the current language and the
// conversation the router shows -- through refs it reads when it needs them, follows the app lock
// (test round 1, T30; locked until the first status says otherwise, so nothing tells content
// before the lock is known), and readies the audio on the first key or pointer press (browsers
// start audio only after the user has touched the page). It renders nothing.

import { useEffect, useMemo, useRef } from "react";
import { useLocation } from "react-router";

import { followAppLock } from "../../bridge/appLockBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { createDesktopNotificationEngine } from "./notificationRuntime";
import { installAudioPriming, soundPlayer } from "./notificationSounds";
import { openConversationOf } from "./openConversation";
import { documentAttended } from "./windowAttention";

export function NotificationOwner({ accountId }: { accountId: string }) {
  const { messages } = useI18n();
  const { pathname } = useLocation();
  const latest = useRef({ copy: messages.notifications.toast, pathname });
  latest.current = { copy: messages.notifications.toast, pathname };
  const locked = useRef(true);

  const engine = useMemo(
    () =>
      createDesktopNotificationEngine({
        now: () => Date.now(),
        windowFocused: () => documentAttended(),
        openConversation: () => openConversationOf(latest.current.pathname),
        appLocked: () => locked.current,
        onWindowShown: (handler) => {
          const onVisibility = () => {
            if (document.visibilityState === "visible") handler();
          };
          document.addEventListener("visibilitychange", onVisibility);
          return () => document.removeEventListener("visibilitychange", onVisibility);
        },
        copy: () => latest.current.copy,
      }),
    [],
  );

  useEffect(
    () =>
      followAppLock((status) => {
        locked.current = status.locked;
      }),
    [],
  );

  useEffect(() => {
    engine.start(accountId);
    return () => engine.stop();
  }, [accountId, engine]);

  useEffect(() => installAudioPriming(document, () => soundPlayer.prime()), []);

  return null;
}
