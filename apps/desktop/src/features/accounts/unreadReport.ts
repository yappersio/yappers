// The open account's unread count for the startup picker (#156): the badge watcher already
// counts what the taskbar or dock icon shows, so the same number goes to the host. The host
// keeps it in the registry, where the picker reads it without opening this store.

import { accountsReportUnread } from "../../bridge/accountsBridge";

let last = -1;

/** Sends `count` when it changed; a refusal is retried by the next change. */
export function reportAccountUnread(count: number): void {
  const value = Math.max(0, Math.floor(count));
  if (value === last) return;
  last = value;
  void accountsReportUnread(value).catch(() => {
    last = -1;
  });
}

/** The tests start from no sent value. */
export function resetAccountUnreadReportForTest(): void {
  last = -1;
}
