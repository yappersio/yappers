// #173: keeps `chatLockStore` on the backend's `chat-lock-changed` events, and reads the status
// again when the window comes back while the session looks open, so a close whose event never came
// still hides the chats. It drops the local traces of every chat that becomes hidden, whoever
// applied the status (the backend also redacts every read, so this is the webview's own copy, not
// the guarantee), and tells the host of real input while the Locked view is open so its idle close
// counts from a person, not a background read.

import { closeChatLock, followChatLock, getChatLockStatus, touchChatLock } from "../../bridge/chatLockBridge";
import type { ChatKey } from "../groups/chatModel";
import { ACTIVITY_EVENTS } from "../lock/idleTimer";
import { purgeChatLockTraces } from "./chatLockPurge";
import { chatLockHiddenFor, chatLockStore } from "./chatLockStore";

/** One input at most this often reaches the host; the host's limit is minutes. */
const TOUCH_GAP_MS = 60_000;
/** One return of the window can say so twice (shown, then focused): one read answers both. */
const RETURN_GAP_MS = 1_000;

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
  let stopped = false;
  let reading = false;
  let lastRead = Number.NEGATIVE_INFINITY;
  const onReturn = () => {
    if (document.visibilityState !== "visible") return;
    if (chatLockStore.getState().status?.sessionOpen !== true) return;
    const now = Date.now();
    if (reading || now - lastRead < RETURN_GAP_MS) return;
    reading = true;
    lastRead = now;
    void getChatLockStatus()
      .then((status) => {
        if (!stopped) chatLockStore.getState().applyStatus(status);
      }, () => undefined)
      .finally(() => { reading = false; });
  };
  window.addEventListener("focus", onReturn);
  document.addEventListener("visibilitychange", onReturn);
  const stopPurging = chatLockStore.subscribe((state, before) => {
    // The first status hides chats nothing was shown of yet.
    if (before.status === null || state.status === before.status) return;
    const hidden = (state.status?.locked ?? []).filter(
      (key) => chatLockHiddenFor(state, key) && !chatLockHiddenFor(before, key),
    );
    if (hidden.length > 0) purgeChatLockTraces(accountId, new Set(hidden));
  });
  const stopFollowing = followChatLock((status) => chatLockStore.getState().applyStatus(status));
  return () => {
    stopped = true;
    for (const type of ACTIVITY_EVENTS) window.removeEventListener(type, onInput, true);
    window.removeEventListener("focus", onReturn);
    document.removeEventListener("visibilitychange", onReturn);
    stopPurging();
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
