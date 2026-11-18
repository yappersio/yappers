import { useEffect, useRef } from "react";

import { openScreenRecordingSettings } from "../../bridge/screenShareBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { useAppLockCovers } from "../lock/appLockStore";

import { createNoticeDesk, type NoticeDesk, type ScreenShareNotice } from "./screenShareNotices";
import { screenPublisher } from "./publishers";
import { mediaRegistry } from "./watchController";

function showNotice(notice: ScreenShareNotice): void {
  const label = notice.openSettings;
  toast.show({
    tone: notice.tone,
    title: notice.title,
    dedupeKey: notice.key,
    owner: "screen-share",
    ...(label === undefined
      ? {}
      : {
          action: {
            label,
            onAction: () => void openScreenRecordingSettings().catch(() => undefined),
          },
        }),
  });
}

/**
 * The toasts of screen sharing (T13; `screenShareNotices.ts`), mounted once by the shell: what
 * lowered the sharer's quality and what ended a share or a watch, once each, in the current
 * language. While the app lock covers the app they wait, and they come once it opens -- the lock
 * stops a share and every watch, and the person is told after the unlock. Renders nothing.
 */
export function ScreenShareNoticeHost(): null {
  const { messages } = useI18n();
  const textRef = useRef(messages.screenShare);
  textRef.current = messages.screenShare;
  const locked = useAppLockCovers();
  const lockedRef = useRef(locked);
  lockedRef.current = locked;
  const deskRef = useRef<NoticeDesk | null>(null);

  useEffect(() => {
    const desk = createNoticeDesk({
      text: () => textRef.current,
      show: showNotice,
      locked: () => lockedRef.current,
      stageShown: () => mediaRegistry.states().some(state =>
        state.phase !== "idle" || (state.ended !== null && state.ended.showStage !== false)),
    });
    deskRef.current = desk;
    const observe = () => desk.observe(screenPublisher.getState(), mediaRegistry.states());
    observe();
    const stops = [screenPublisher.subscribe(observe), mediaRegistry.subscribe(observe)];
    return () => {
      for (const stop of stops) stop();
      deskRef.current = null;
    };
  }, []);

  useEffect(() => {
    deskRef.current?.lockChanged();
  }, [locked]);

  return null;
}
