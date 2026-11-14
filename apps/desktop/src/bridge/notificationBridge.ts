// System notifications bridge (test round 1, T5 follow-up). Mirrors the one Tauri command
// registered from `src-tauri/src/system_notification.rs`, `show_system_notification`, and the
// `notification-clicked` event the desktop sends when the person clicks a notification it showed
// (Windows; elsewhere the platform reports no click, so the event never comes). A notification is
// shown with a target of the app's own, opaque to the desktop, which comes back with the click.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { NotificationHistory } from "../app/notifications/noticeTarget";
import type { ChatLockNoticeCopy } from "../app/notifications/notificationText";
import { isMobileRuntime } from "../shared/platform/mobileRuntime";

export const NOTIFICATION_CLICKED_EVENT = "notification-clicked";

export interface SystemNotificationRequest {
  title: string;
  body: string;
  /** Text the click gives back, or `null` for a notification that opens nothing. */
  target: string | null;
  history?: NotificationHistory;
  /** #173: the localized words a locked chat's notice uses, whatever the caller sent. */
  copy?: ChatLockNoticeCopy;
}

/** Asks the desktop to show a system notification; it never rejects for one it could not show. */
export function showSystemNotification(request: SystemNotificationRequest): Promise<void> {
  return invoke<void>("show_system_notification", {
    title: request.title,
    body: request.body,
    target: request.target,
    ...(request.history ? { history: request.history } : {}),
    ...(request.copy ? { copy: request.copy } : {}),
  });
}

/** A confirmed read clears only this account/conversation's desktop history. */
export async function clearSystemNotifications(history: NotificationHistory): Promise<void> {
  if (isMobileRuntime()) return;
  await invoke<void>("clear_system_notifications", { history });
}

/**
 * Calls `onClick` with the target text of each notification the person clicks, until the stop
 * this returns is called. Where there is no native side (the preview, the tests) it hears nothing.
 */
export function followNotificationClicks(onClick: (target: string) => void): () => void {
  let stopped = false;
  let unlisten: UnlistenFn | null = null;
  void listen<unknown>(NOTIFICATION_CLICKED_EVENT, (event) => {
    if (!stopped && typeof event.payload === "string") onClick(event.payload);
  }).then(
    (stopListening) => {
      if (stopped) stopListening();
      else unlisten = stopListening;
    },
    () => undefined,
  );
  return () => {
    stopped = true;
    unlisten?.();
  };
}
