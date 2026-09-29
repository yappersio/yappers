// System notifications (plan slice T5), through `@tauri-apps/plugin-notification`, which the
// desktop registers with its default permission set (`src-tauri/src/lib.rs`,
// `capabilities/main.json`). A notification carries a title and a body and no sound of its own:
// the sounds are Hub's (`notificationSounds.ts`), so the system's default chime must not double
// them. The plugin reports no click on desktop (its action listener is mobile only), so a
// notification cannot open its conversation; what a click does is the operating system's. Desktop
// grants notifications without asking, but the permission is still checked once, so a platform
// that asks (or refuses) is honoured. Every call is best effort: the preview and the tests have
// no native side, and a refused notification is not an app error.

import {
  isPermissionGranted,
  requestPermission,
  sendNotification,
} from "@tauri-apps/plugin-notification";

import type { Notice } from "./notificationText";

/** The plugin functions the notifier uses; tests pass fakes. */
export interface NotificationApi {
  isPermissionGranted(): Promise<boolean>;
  requestPermission(): Promise<string>;
  sendNotification(options: { title: string; body: string }): void;
}

export interface OsNotifier {
  show(notice: Notice): void;
}

const pluginApi: NotificationApi = { isPermissionGranted, requestPermission, sendNotification };

export function createOsNotifier(api: NotificationApi = pluginApi): OsNotifier {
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
        if (!granted) return;
        try {
          api.sendNotification({ title: notice.title, body: notice.body });
        } catch {
          // No native side (preview, tests): nothing to recover.
        }
      });
    },
  };
}
