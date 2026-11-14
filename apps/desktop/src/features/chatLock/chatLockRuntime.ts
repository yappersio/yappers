// #173: keeps `chatLockStore` on the backend's `chat-lock-changed` events, drops the local
// traces of a closed session's chats as soon as the session closes (the backend also redacts every
// read, so this is the webview's own copy, not the guarantee), and tells the host of real input
// while the Locked view is open so its idle close counts from a person, not a background read.

import { followChatLock, touchChatLock } from "../../bridge/chatLockBridge";
import { ACTIVITY_EVENTS } from "../lock/idleTimer";
import { purgeChatLockTraces } from "./chatLockPurge";
import { chatLockStore } from "./chatLockStore";

/** One input at most this often reaches the host; the host's limit is minutes. */
const TOUCH_GAP_MS = 60_000;

/** Starts following the lock for `accountId`; the returned stop ends the follower. */
export function startChatLockRuntime(accountId: string): () => void {
  let lastTouch = 0;
  const onInput = () => {
    if (chatLockStore.getState().status?.sessionOpen !== true) return;
    const now = Date.now();
    if (now - lastTouch < TOUCH_GAP_MS) return;
    lastTouch = now;
    touchChatLock();
  };
  for (const type of ACTIVITY_EVENTS) {
    window.addEventListener(type, onInput, { capture: true, passive: true });
  }
  const stopFollowing = followChatLock((status) => {
    const previous = chatLockStore.getState().session;
    chatLockStore.getState().applyStatus(status);
    if (!status.sessionOpen && previous !== null) {
      purgeChatLockTraces(accountId, new Set(previous.chats));
    }
  });
  return () => {
    for (const type of ACTIVITY_EVENTS) window.removeEventListener(type, onInput, true);
    stopFollowing();
  };
}
