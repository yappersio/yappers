// The shell-level owner of the notifications (plan slice T5), mounted by `DesktopShell` so they
// work on every route and while the window sits in the background or the tray. One engine per
// account: started when the account is active, ended when it leaves. The engine is not React; this
// component only hands it what React owns -- the wording of the current language and the
// conversation the router shows -- through refs it reads when it needs them, and readies the
// audio on the first key or pointer press (browsers start audio only after the user has touched
// the page). It renders nothing.

import { useEffect, useMemo, useRef } from "react";
import { useLocation } from "react-router";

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

  const engine = useMemo(
    () =>
      createDesktopNotificationEngine({
        now: () => Date.now(),
        windowFocused: () => documentAttended(),
        openConversation: () => openConversationOf(latest.current.pathname),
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

  useEffect(() => {
    engine.start(accountId);
    return () => engine.stop();
  }, [accountId, engine]);

  useEffect(() => installAudioPriming(document, () => soundPlayer.prime()), []);

  return null;
}
