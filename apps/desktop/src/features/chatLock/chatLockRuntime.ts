// #173: keeps `chatLockStore` on the backend's `chat-lock-changed` events, and drops the local
// traces of a closed session's chats as soon as the session closes (the backend also redacts every
// read, so this is the webview's own copy, not the guarantee).

import { followChatLock } from "../../bridge/chatLockBridge";
import { purgeChatLockTraces } from "./chatLockPurge";
import { chatLockStore } from "./chatLockStore";

/** Starts following the lock for `accountId`; the returned stop ends the follower. */
export function startChatLockRuntime(accountId: string): () => void {
  return followChatLock((status) => {
    const previous = chatLockStore.getState().session;
    chatLockStore.getState().applyStatus(status);
    if (!status.sessionOpen && previous !== null) {
      purgeChatLockTraces(accountId, new Set(previous.chats));
    }
  });
}
