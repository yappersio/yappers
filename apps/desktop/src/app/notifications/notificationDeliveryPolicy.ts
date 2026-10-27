import { shownNotice, type Attention } from "./notificationDecision";
import type { Notice, NotificationCopy } from "./notificationText";
import type { SoundKind } from "./soundPalettes";

export function playsLocalNotificationSound(
  kind: SoundKind,
  state: { mobile: boolean; android: boolean; visible: boolean; osEnabled: boolean },
): boolean {
  return (
    !state.mobile ||
    kind === "voiceJoin" ||
    kind === "voiceLeave" ||
    !state.osEnabled ||
    (state.android && state.visible)
  );
}

/** Content-off wording is already selected by the watcher, exactly as before the inbox. */
export function deliveredNotice(
  attention: Attention,
  notice: Notice,
  copy: NotificationCopy,
  mobile: boolean,
): Notice {
  const shown = shownNotice(attention, notice, copy);
  return mobile && notice.target ? { ...shown, target: notice.target } : shown;
}
