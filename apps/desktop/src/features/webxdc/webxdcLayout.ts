// How an open Yapp is laid out (miniapp-capabilities 4.8): beside the chat (the docked pane),
// focused (the Yapp is the main stage and the chat a strip at its end, which the person shows or
// hides), or full screen (only the Yapp, under a host bar the Yapp cannot paint over). Each Yapp
// remembers its last layout, and each chat whether its strip is shown, on this device and for this
// account only. On a phone-sized window every layout is full screen, and the chat is a drawer
// under the Yapp.

import { accountStorage } from "../../shared/storage/scopedStorage";
import { SHEET_BELOW_PX } from "./paneLayout";

export type YappLayout = "chat" | "focus" | "full";

const LAYOUTS: readonly YappLayout[] = ["chat", "focus", "full"];
const LAYOUT_KEY = "hub.webxdc.layout.";
const CHAT_KEY = "hub.webxdc.chat.";
const CHAT_MIN_PX = 300;
const CHAT_MAX_PX = 400;
const CHAT_SHARE = 0.3;

type Store = Pick<Storage, "getItem" | "setItem"> | null | undefined;

/** The account's own storage (`scopedStorage`): one account never reads another's layouts. */
function storage(given?: Store): Store {
  return given !== undefined ? given : accountStorage;
}

/** The layout `instance` was last left in on this device; beside the chat when none. */
export function readYappLayout(instance: string, given?: Store): YappLayout {
  try {
    const held = storage(given)?.getItem(LAYOUT_KEY + instance);
    return LAYOUTS.includes(held as YappLayout) ? (held as YappLayout) : "chat";
  } catch {
    return "chat";
  }
}

export function writeYappLayout(instance: string, layout: YappLayout, given?: Store): void {
  try {
    storage(given)?.setItem(LAYOUT_KEY + instance, layout);
  } catch {
    // A view toggle: losing it only reopens beside the chat.
  }
}

/** Whether the chat beside a focused or full-screen Yapp of `chat` is shown; shown when unknown. */
export function readChatShown(chat: string, given?: Store): boolean {
  try {
    return storage(given)?.getItem(CHAT_KEY + chat) !== "hidden";
  } catch {
    return true;
  }
}

export function writeChatShown(chat: string, shown: boolean, given?: Store): void {
  try {
    storage(given)?.setItem(CHAT_KEY + chat, shown ? "shown" : "hidden");
  } catch {
    // A view toggle, as above.
  }
}

/** The layout a window `viewportWidth` wide gives: a phone has no beside-the-chat or focus. */
export function effectiveLayout(layout: YappLayout, viewportWidth: number): YappLayout {
  return viewportWidth < SHEET_BELOW_PX ? "full" : layout;
}

/** How wide the chat strip beside a focused Yapp is on a stage `stageWidth` wide. */
export function chatStripWidth(stageWidth: number): number {
  return Math.round(Math.min(CHAT_MAX_PX, Math.max(CHAT_MIN_PX, stageWidth * CHAT_SHARE)));
}

/**
 * The layouts the header's buttons lead to from `layout`. Leaving full screen (its button or Esc)
 * goes back to `beforeFull`, the layout full screen was entered from (owner bug 2026-12-04: it
 * always went to focus, so the Space's channel list stayed folded after the round trip); a Yapp
 * that opened in full screen has none and leaves to focus.
 */
export function layoutActions(
  layout: YappLayout,
  beforeFull: Exclude<YappLayout, "full"> = "focus",
): { focus: YappLayout; full: YappLayout } {
  return {
    focus: layout === "focus" ? "chat" : "focus",
    full: layout === "full" ? beforeFull : "full",
  };
}

/** The key a chat is remembered under. */
export function chatLayoutKey(chat: { kind: string; peerAccountId?: string; roomId?: string; channelId?: string }): string {
  return chat.kind === "dm" ? `dm:${chat.peerAccountId ?? ""}` : `${chat.kind}:${chat.roomId ?? ""}:${chat.channelId ?? ""}`;
}

// Whether an app room has a chat (its channel names one, #214): the room's page knows it from the
// channel list, the pane reads it. A room whose chat is off shows the Yapp only.
const roomChats = new Map<string, boolean>();
const roomChatListeners = new Set<() => void>();

export function setAppRoomHasChat(key: string, hasChat: boolean): void {
  if (roomChats.get(key) === hasChat) return;
  roomChats.set(key, hasChat);
  for (const listener of [...roomChatListeners]) listener();
}

export function appRoomHasChat(key: string): boolean {
  return roomChats.get(key) ?? false;
}

export function subscribeAppRoomChat(listener: () => void): () => void {
  roomChatListeners.add(listener);
  return () => roomChatListeners.delete(listener);
}
