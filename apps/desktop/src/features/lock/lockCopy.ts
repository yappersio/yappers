// The wording of the current language, for the lock code that tells the person something without
// being a component (the lock action's failure notice). The lock owner hands over the catalog
// whenever the language changes; until it does, and in tests, the English catalog stands.

import { enCatalog } from "../../i18n/catalogs/en";
import type { MessageCatalog } from "../../i18n/types";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

let current: MessageCatalog["lock"] = enCatalog.lock;
let currentChatLock: MessageCatalog["chatLock"] = enCatalog.chatLock;
let currentAppLockedNotice: string = enCatalog.notifications.toast.lockedBody;

export function setLockCopy(
  copy: MessageCatalog["lock"],
  chatLock: MessageCatalog["chatLock"] = enCatalog.chatLock,
  appLockedNotice: string = enCatalog.notifications.toast.lockedBody,
): void {
  current = copy;
  currentChatLock = chatLock;
  currentAppLockedNotice = appLockedNotice;
}

/** H6: the body of the one notice a locked app shows, which the host puts on every notice then. */
export function appLockedNoticeBody(): string {
  return currentAppLockedNotice;
}

export function lockCopy(): MessageCatalog["lock"] {
  return platformLockCopy(current);
}

/** The chat-lock words a non-component action needs (removing the password unlocks its chats). */
export function chatLockCopy(): MessageCatalog["chatLock"] {
  return currentChatLock;
}

export function platformLockCopy(copy: MessageCatalog["lock"], mobile = isMobileRuntime()): MessageCatalog["lock"] {
  if (!mobile) return copy;
  return { ...copy, settings: { ...copy.settings,
    groupDescriptionOff: copy.settings.groupDescriptionOffMobile,
    groupDescriptionOn: copy.settings.groupDescriptionOnMobile,
    protects: copy.settings.protectsMobile,
    removeDescription: copy.settings.removeDescriptionMobile,
    removeConfirmDescription: copy.settings.removeConfirmDescriptionMobile,
    idleDescription: copy.settings.idleDescriptionMobile,
  } };
}
