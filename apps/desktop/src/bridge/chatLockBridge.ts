import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import type { ChatKey } from "../features/groups/chatModel";
import { isChatKey } from "../features/groups/chatModel";
import { BridgeValidationError } from "./commandErrors";
import {
  array,
  assertBoolean,
  assertSafeCount,
  exactKeys,
  record,
} from "./scopedValidation";

// The chat lock (#173): the device-local lock of a DM or group chat. The backend owns the rows,
// the gate and the open session; this bridge mirrors its eight commands and the
// `chat-lock-changed` event. A locked chat's content never crosses the host while the Locked
// chats session is closed, whatever the renderer asks.

export const CHAT_LOCK_CHANGED_EVENT = "chat-lock-changed";

export interface ChatLockStatus {
  /** A gate method exists: a platform prompt or an app password. */
  canLock: boolean;
  /** This platform can raise a fresh user-presence prompt. */
  deviceAuth: boolean;
  /** An app password is set. */
  appPassword: boolean;
  /** At least one chat is locked and the entry is not hidden. */
  entryVisible: boolean;
  /** Unread messages in locked chats; `null` when the entry is hidden. */
  entryUnread: number | null;
  /** A secret code is set: the chat search may try one on Enter. */
  codeSet: boolean;
  /** Every locked chat, always filled: surfaces hide these rows from the first status on. */
  locked: ChatKey[];
  /** The Locked chats session is open in this process. */
  sessionOpen: boolean;
  /** Grows with every change in the backend process. */
  seq: number;
}

export interface ChatLockSession {
  status: ChatLockStatus;
  /** Every locked chat, as `dm:<64 hex>` or `group:<64 hex>`. */
  chats: ChatKey[];
  entryHidden: boolean;
}

/** The localized words the host shows and whether the gate must ask for the app password. */
export interface ChatLockGateCopy {
  reason: string;
  usePassword: boolean;
}

export type ChatLockErrorCode =
  | "chat_locked"
  | "chat_lock_unavailable"
  | "chat_lock_cancelled"
  | "chat_lock_no_match"
  | "chat_lock_code_invalid"
  | "chat_lock_failed";

function parseStatus(value: unknown, context = "Chat lock status"): ChatLockStatus {
  const status = record(value, context);
  exactKeys(
    status,
    [
      "canLock",
      "deviceAuth",
      "appPassword",
      "entryVisible",
      "entryUnread",
      "codeSet",
      "locked",
      "sessionOpen",
      "seq",
    ],
    context,
  );
  for (const key of ["canLock", "deviceAuth", "appPassword", "entryVisible", "codeSet", "sessionOpen"])
    assertBoolean(status[key], `${context} ${key}`);
  if (status.entryUnread !== null) assertSafeCount(status.entryUnread, `${context} entryUnread`);
  assertSafeCount(status.seq, `${context} seq`);
  const locked = array(status.locked, `${context} locked`);
  if (locked.length > 10_000 || !locked.every(isChatKey))
    throw new BridgeValidationError(`${context} locked chats are invalid`);
  const canLock = status.canLock === true, deviceAuth = status.deviceAuth === true;
  const appPassword = status.appPassword === true, entryVisible = status.entryVisible === true;
  const codeSet = status.codeSet === true, sessionOpen = status.sessionOpen === true;
  if (canLock !== (deviceAuth || appPassword))
    throw new BridgeValidationError(`${context} canLock is inconsistent`);
  if (entryVisible && status.entryUnread === null)
    throw new BridgeValidationError(`${context} entryUnread is missing`);
  return {
    canLock,
    deviceAuth,
    appPassword,
    entryVisible,
    entryUnread: status.entryUnread as number | null,
    codeSet,
    locked: locked as ChatKey[],
    sessionOpen,
    seq: status.seq as number,
  };
}

function parseSession(value: unknown, context = "Chat lock session"): ChatLockSession {
  const session = record(value, context);
  exactKeys(session, ["status", "chats", "entryHidden"], context);
  const chats = array(session.chats, `${context} chats`);
  if (chats.length > 10_000 || !chats.every(isChatKey))
    throw new BridgeValidationError(`${context} chats are invalid`);
  assertBoolean(session.entryHidden, `${context} entryHidden`);
  const status = parseStatus(session.status, `${context} status`);
  if (!status.sessionOpen)
    throw new BridgeValidationError(`${context} is not open`);
  return { status, chats: chats as ChatKey[], entryHidden: session.entryHidden };
}

function boundedReason(reason: string): string {
  if (typeof reason !== "string") throw new BridgeValidationError("Chat lock reason is invalid");
  return Array.from(reason).slice(0, 256).join("");
}

/** The status. `refreshDeviceAuth` asks the platform again; the settings page does. */
export function getChatLockStatus(refreshDeviceAuth = false): Promise<ChatLockStatus> {
  return invoke<unknown>(
    "chat_lock_status",
    refreshDeviceAuth ? { refreshDeviceAuth: true } : {},
  ).then(parseStatus);
}

/** Records real input while the Locked view is open; the host owns the idle limit. */
export function touchChatLock(): void {
  void invoke("chat_lock_touch").catch(() => undefined);
}

/** Opens the Locked chats view: a fresh platform prompt, or the app password when asked for. */
export function openChatLock(copy: ChatLockGateCopy, password: string | null = null): Promise<ChatLockSession> {
  return invoke<unknown>("chat_lock_open", {
    password,
    copy: { reason: boundedReason(copy.reason), usePassword: copy.usePassword },
  }).then(parseSession);
}

/** Opens the Locked chats view with the secret code; a miss is `chat_lock_no_match`. */
export function openChatLockWithCode(code: string): Promise<ChatLockSession> {
  if (typeof code !== "string") throw new BridgeValidationError("Chat lock code is invalid");
  return invoke<unknown>("chat_lock_open_with_code", { code }).then(parseSession);
}

/** Closes the session; the view's Lock, a route change and the app lock all do this. */
export function closeChatLock(): Promise<ChatLockStatus> {
  return invoke<unknown>("chat_lock_close").then(parseStatus);
}

/** Locks or unlocks one chat. */
export function setChatLock(
  chat: ChatKey,
  locked: boolean,
  copy: ChatLockGateCopy,
  password: string | null = null,
): Promise<ChatLockStatus> {
  return invoke<unknown>("chat_lock_set", {
    chat,
    locked,
    password,
    copy: { reason: boundedReason(copy.reason), usePassword: copy.usePassword },
  }).then(parseStatus);
}

/** Sets (`code`) or removes (`null`) the secret code; `null` also clears the hidden entry. */
export function setChatLockCode(code: string | null): Promise<ChatLockSession> {
  return invoke<unknown>("chat_lock_set_code", { code }).then(parseSession);
}

/** Shows or hides the Locked chats entry; hiding needs a set code. */
export function setChatLockEntryHidden(hidden: boolean): Promise<ChatLockSession> {
  return invoke<unknown>("chat_lock_set_entry_hidden", { hidden }).then(parseSession);
}

/** Clears the secret code and the hidden entry after the gate; the chats stay locked. */
export function resetChatLockCode(copy: ChatLockGateCopy, password: string | null = null): Promise<ChatLockStatus> {
  return invoke<unknown>("chat_lock_reset_code", {
    password,
    copy: { reason: boundedReason(copy.reason), usePassword: copy.usePassword },
  }).then(parseStatus);
}

/** Hands on every well-formed `chat-lock-changed` event. */
export function listenForChatLock(onStatus: (status: ChatLockStatus) => void): Promise<UnlistenFn> {
  return listen<unknown>(CHAT_LOCK_CHANGED_EVENT, (event) => {
    let parsed: ChatLockStatus;
    try {
      parsed = parseStatus(event.payload, "Chat lock event");
    } catch {
      return;
    }
    onStatus(parsed);
  });
}

/** Follows the lock: one read and every event after, handing on statuses newer by `seq`. */
export function followChatLock(onStatus: (status: ChatLockStatus) => void): () => void {
  let stopped = false;
  let lastSeq = -1;
  let unlisten: UnlistenFn | null = null;
  const handOn = (status: ChatLockStatus) => {
    if (stopped || status.seq < lastSeq) return;
    lastSeq = status.seq;
    onStatus(status);
  };
  void listenForChatLock(handOn).then(
    (stopListening) => {
      if (stopped) stopListening();
      else unlisten = stopListening;
    },
    () => undefined,
  );
  void getChatLockStatus().then(handOn, () => undefined);
  return () => {
    stopped = true;
    unlisten?.();
  };
}

export { parseSession as parseChatLockSession, parseStatus as parseChatLockStatus };
