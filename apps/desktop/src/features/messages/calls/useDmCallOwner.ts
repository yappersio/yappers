// Mounts the DM call owner (`dmCallOwner.ts`) for the calling component's lifetime, restarted per
// account, on the real app: the bridge's listeners, the notification preferences, the applied
// look's sound palette, the system notifier and the toast deck. It also watches for a voice call
// that ends without the person (`voiceLossNotice.ts`, the other half of the one-call table), and
// hands the current language to the code that speaks without being a component
// (`callMessages.ts`).

import { useEffect, useRef } from "react";

import { notificationPreferencesStore } from "../../../app/notifications/notificationPreferences";
import { soundPlayer } from "../../../app/notifications/notificationSounds";
import { createOsNotifier } from "../../../app/notifications/osNotifier";
import { documentAttended } from "../../../app/notifications/windowAttention";
import {
  listenForDmCallChanges,
  listenForDmCallEnded,
  listenForDmCallIncoming,
} from "../../../bridge/dmCallsBridge";
import { useI18n } from "../../../i18n/I18nProvider";
import type { MessageCatalog } from "../../../i18n/types";
import { appliedAppearanceStore } from "../../../shared/theme/applyAppearance";
import { toast } from "../../../shared/ui/overlay/toast";
import { setCallMessages } from "../../calls/callMessages";
import { watchVoiceLoss } from "../../calls/voiceLossNotice";
import {
  fetchScopedSpaceChannels,
  fetchScopedSpaceList,
} from "../../scopedSpaces/scopedSpaceQueries";
import { scopedSpaceQueryStore } from "../../scopedSpaces/scopedSpaceQueryStore";
import { scopedVoiceStore } from "../../scopedSpaces/scopedVoiceStore";

import { createDmCallRinger } from "./dmCallAlerts";
import { refreshDmCallState } from "./dmCallActions";
import { dmCallLogStore } from "./dmCallLogStore";
import { createDmCallOwner, type DmCallOwner } from "./dmCallOwner";
import { peerNameOf } from "./dmCallPeer";
import { dmCallStore } from "./dmCallStore";

/** Calls `handler` when the window becomes visible or takes focus again. */
function onWindowShown(handler: () => void): () => void {
  const onVisibility = () => {
    if (document.visibilityState === "visible") handler();
  };
  document.addEventListener("visibilitychange", onVisibility);
  window.addEventListener("focus", handler);
  return () => {
    document.removeEventListener("visibilitychange", onVisibility);
    window.removeEventListener("focus", handler);
  };
}

function createProductionOwner(messages: () => MessageCatalog): DmCallOwner {
  return createDmCallOwner({
    store: dmCallStore,
    logStore: dmCallLogStore,
    listenChanged: listenForDmCallChanges,
    listenIncoming: listenForDmCallIncoming,
    listenEnded: listenForDmCallEnded,
    refresh: () => refreshDmCallState(dmCallStore),
    ringer: createDmCallRinger({
      player: soundPlayer,
      preferences: () => notificationPreferencesStore.getState().preferences,
      experience: () => appliedAppearanceStore.getState().effective.experience,
      every: (tick, ms) => {
        const timer = window.setInterval(tick, ms);
        return () => window.clearInterval(timer);
      },
    }),
    notifier: createOsNotifier(),
    preferences: () => notificationPreferencesStore.getState().preferences,
    attended: () => documentAttended(),
    messages,
    peerName: peerNameOf,
    notify: (notice) => void toast.show(notice),
    onShown: onWindowShown,
  });
}

export function useDmCallOwner(accountId: string): void {
  const { messages } = useI18n();
  const latest = useRef(messages);
  latest.current = messages;
  const ownerRef = useRef<DmCallOwner | null>(null);
  ownerRef.current ??= createProductionOwner(() => latest.current);

  useEffect(() => {
    setCallMessages(messages);
  }, [messages]);

  useEffect(() => {
    const owner = ownerRef.current;
    if (owner === null) return;
    owner.start(accountId);
    return () => owner.stop();
  }, [accountId]);

  useEffect(
    () =>
      watchVoiceLoss({
        store: scopedVoiceStore,
        queryStore: scopedSpaceQueryStore,
        refresh: async (spaceId) => {
          await Promise.allSettled([
            fetchScopedSpaceList(scopedSpaceQueryStore),
            fetchScopedSpaceChannels(scopedSpaceQueryStore, spaceId),
          ]);
        },
        messages: () => latest.current,
        notify: (notice) => void toast.show(notice),
      }),
    [accountId],
  );
}
