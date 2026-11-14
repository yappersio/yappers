// #173: keeps `chatLockStore` on the backend's `chat-lock-changed` events, drops the local
// traces of a closed session's chats as soon as the session closes (the backend also redacts every
// read, so this is the webview's own copy, not the guarantee), and tells the host of real input
// while the Locked view is open so its idle close counts from a person, not a background read.

import { closeChatLock, followChatLock, touchChatLock } from "../../bridge/chatLockBridge";
import type { ChatKey } from "../groups/chatModel";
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

/** Whether the Chats list route is showing (the Locked view lives in it). */
function isChatsListRoute(pathname: string): boolean {
  const path = pathname.replace(/\/+$/u, "");
  return path === "/messages" || path === "/messages/classic";
}

/** The locked chat a route shows, when it shows one. */
function chatKeyOfRoute(pathname: string): ChatKey | null {
  const classic = /^\/messages\/classic\/([a-f0-9]{64})$/u.exec(pathname);
  if (classic !== null) return `dm:${classic[1]}`;
  const group = /^\/messages\/groups\/([a-f0-9]{64})$/u.exec(pathname);
  if (group !== null) return `group:${group[1]}`;
  return null;
}

/**
 * Whether `pathname` keeps the open session: the Chats list in Locked view, or a locked chat's
 * route. Pure, so the route model can be tested.
 */
export function chatLockRouteKeepsSession(
  pathname: string,
  lockedView: boolean,
  lockedKeys: ReadonlySet<ChatKey>,
): boolean {
  if (lockedView && isChatsListRoute(pathname)) return true;
  const key = chatKeyOfRoute(pathname);
  return key !== null && lockedKeys.has(key);
}

/**
 * Applies the route rule after a route change: a session the new route does not keep is closed
 * here, the one place that decides it. No component cleanup closes the session.
 */
export function chatLockRouteChanged(pathname: string): void {
  const state = chatLockStore.getState();
  if (state.status?.sessionOpen !== true) return;
  const lockedKeys = new Set<ChatKey>((state.status.locked ?? []).map((key) => key as ChatKey));
  if (chatLockRouteKeepsSession(pathname, state.lockedView, lockedKeys)) return;
  void closeChatLock().then(
    (status) => chatLockStore.getState().applyStatus(status),
    () => undefined,
  );
}
