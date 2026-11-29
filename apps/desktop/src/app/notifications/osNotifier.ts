// System notifications (plan slice T5), shown through the desktop's own command
// (`bridge/notificationBridge.ts`, `src-tauri/src/system_notification.rs`): on Windows it hears the
// click on a toast, which `@tauri-apps/plugin-notification` (registered for the permission, in
// `src-tauri/src/lib.rs` and `capabilities/main.json`) cannot on desktop. A notification carries a
// title and a body and no sound of its own: the sounds are Hub's (`notificationSounds.ts`), so the
// system's default chime must not double them. It also carries the target its notice names
// (`noticeTarget.ts`), which the click gives back so the conversation opens
// (`openNoticeTarget.ts`); a platform that hears no click drops it, and a click does what the
// operating system does. Desktop grants notifications without asking, but the permission is still
// checked once, so a platform that asks (or refuses) is honoured. Every call is best effort: the
// preview and the tests have no native side, and a refused notification is not an app error.

import { isPermissionGranted, requestPermission } from "@tauri-apps/plugin-notification";

import {
  showSystemNotification,
  type SystemNotificationRequest,
} from "../../bridge/notificationBridge";
import { encodeNoticeTarget } from "./noticeTarget";
import { appLockedNoticeBody } from "../../features/lock/lockCopy";
import type { ChatLockNoticeCopy, Notice } from "./notificationText";
import { logSuppressed } from "./notificationGateLog";

/** The functions the notifier uses; tests pass fakes. */
export interface NotificationApi {
  isPermissionGranted(): Promise<boolean>;
  requestPermission(): Promise<string>;
  sendNotification(request: SystemNotificationRequest): Promise<void>;
}

export interface OsNotifier {
  show(notice: Notice): void;
}

const nativeApi: NotificationApi = {
  isPermissionGranted,
  requestPermission,
  sendNotification: showSystemNotification,
};

/**
 * The desktop notifier. `chatLockCopy` gives the reader's two content-free words; every notice
 * carries them, so the host can rewrite a locked chat's toast even when the page did not know
 * the chat is locked, and the locked app's notice body, which the host puts on every notice
 * while the app is locked (H6).
 */
export function createOsNotifier(
  chatLockCopy: () => ChatLockNoticeCopy,
  api: NotificationApi = nativeApi,
): OsNotifier {
  let permission: Promise<boolean> | null = null;

  /** Whether notifications are allowed; a refusal or a failure is asked again next time. */
  function allowed(): Promise<boolean> {
    if (permission === null) {
      const asked = (async () => {
        try {
          return (await api.isPermissionGranted()) || (await api.requestPermission()) === "granted";
        } catch {
          return false;
        }
      })();
      permission = asked;
      void asked.then((granted) => {
        if (!granted && permission === asked) permission = null;
      });
    }
    return permission;
  }

  return {
    show(notice) {
      void allowed().then((granted) => {
        if (!granted) return logSuppressed("other", "permission_denied");
        const request: SystemNotificationRequest = {
          title: notice.title,
          body: notice.body,
          target: notice.target === undefined ? null : encodeNoticeTarget(notice.target),
          ...(notice.history ? { history: notice.history } : {}),
          copy: { ...chatLockCopy(), appLocked: appLockedNoticeBody() },
        };
        try {
          void Promise.resolve(api.sendNotification(request)).catch(() => undefined);
        } catch {
          // No native side (preview, tests): nothing to recover.
        }
      });
    },
  };
}
