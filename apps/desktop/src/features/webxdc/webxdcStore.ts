// Mini apps as the UI holds them (note 33, S4): the platform's answer, each open conversation's
// instances (read from the host, never from a message body), the one runner a window may have,
// and which App info or Add app dialog is open. The host owns the instance rows, the bundle and
// the native view; this store only says what the chrome shows.

import { useEffect } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import type { DmAttachmentSnapshot } from "../../bridge/backend";
import type { ScopedMessageAttachment } from "../../bridge/scopedMessageDto";
import type { ChatKey } from "../groups/chatModel";
import {
  webxdcChannelInstance,
  webxdcInstances,
  webxdcPlatformStatus,
  type WebxdcAnyInstance,
  type WebxdcChannelInstance,
  type WebxdcInstance,
} from "../../bridge/webxdcBridge";

/** The conversation an instance lives in, as the chrome names it: a DM, or a group or Space text channel (S5). */
export type WebxdcChat =
  | { kind: "dm"; peerAccountId: string; name: string }
  | { kind: "channel"; roomId: string; channelId: string; name: string };

/** The chat-lock key of `chat` (`chatLockStore`): the DM, or the channel's Space or group. */
export function webxdcChatLockKey(chat: WebxdcChat): ChatKey {
  return chat.kind === "dm" ? `dm:${chat.peerAccountId}` : `group:${chat.roomId}`;
}

export type WebxdcRunnerPhase = "opening" | "open" | "failed";

export interface WebxdcRunner {
  instance: WebxdcAnyInstance;
  chat: WebxdcChat;
  selfName: string;
  /** Who sent the app, as its card names them: the pane's "sent by" and App info's "added by". */
  senderName: string;
  /** The bundle's file in its DM or channel message: fetched first when it is not on this device. */
  bundle: DmAttachmentSnapshot | ScopedMessageAttachment;
  phase: WebxdcRunnerPhase;
  errorCode: string | null;
  /** Bumped by Try again so the pane starts the open once more. */
  attempt: number;
}

export interface WebxdcState {
  accountId: string | null;
  /** Whether this platform runs mini apps; null until the host answered. */
  available: boolean | null;
  /** Instances by peer account, oldest first. */
  instances: ReadonlyMap<string, readonly WebxdcInstance[]>;
  /** Channel apps by their message's create operation; `null`: the `.xdc` is a plain file. */
  channelApps: ReadonlyMap<string, WebxdcChannelInstance | null>;
  runner: WebxdcRunner | null;
  info: { instance: string; chat: WebxdcChat; addedBy: string } | null;
  addTo: WebxdcChat | null;
}

const EMPTY: Omit<WebxdcState, "accountId"> = {
  available: null,
  instances: new Map(),
  channelApps: new Map(),
  runner: null,
  info: null,
  addTo: null,
};

export const webxdcStore = createStore<WebxdcState>()(() => ({ accountId: null, ...EMPTY }));

export function useWebxdcStore<Selected>(selector: (state: WebxdcState) => Selected): Selected {
  return useStore(webxdcStore, selector);
}

/** A new account starts with nothing of the last one's (the host closed its view already). */
export function activateWebxdcAccount(accountId: string | null): void {
  if (webxdcStore.getState().accountId === accountId) return;
  webxdcStore.setState({ accountId, ...EMPTY, instances: new Map(), channelApps: new Map() });
  if (accountId === null) return;
  void webxdcPlatformStatus().then(
    (status) => {
      if (webxdcStore.getState().accountId === accountId) webxdcStore.setState({ available: status.available });
    },
    () => {
      if (webxdcStore.getState().accountId === accountId) webxdcStore.setState({ available: false });
    },
  );
}

/** Read one conversation's instances again; a failed read keeps what was shown. */
export async function refreshWebxdcInstances(peerAccountId: string): Promise<void> {
  const accountId = webxdcStore.getState().accountId;
  if (accountId === null) return;
  try {
    const list = await webxdcInstances(peerAccountId);
    if (webxdcStore.getState().accountId !== accountId) return;
    const instances = new Map(webxdcStore.getState().instances);
    instances.set(peerAccountId, list);
    const runner = webxdcStore.getState().runner;
    const fresh = runner === null ? undefined : list.find((item) => item.instance === runner.instance.instance);
    webxdcStore.setState({
      instances,
      runner: runner !== null && fresh !== undefined ? { ...runner, instance: fresh } : runner,
    });
  } catch {
    // A locked chat or a busy store answers later; the cards keep their last state.
  }
}

/**
 * Read one channel message's app again (S5): the host writes the instance the first time a card
 * asks. A failed read keeps what was shown.
 */
export async function refreshChannelApp(roomId: string, channelId: string, operationId: string): Promise<void> {
  const accountId = webxdcStore.getState().accountId;
  if (accountId === null) return;
  try {
    const app = await webxdcChannelInstance(roomId, channelId, operationId);
    if (webxdcStore.getState().accountId !== accountId) return;
    const channelApps = new Map(webxdcStore.getState().channelApps);
    channelApps.set(operationId, app);
    const runner = webxdcStore.getState().runner;
    webxdcStore.setState({
      channelApps,
      runner: runner !== null && app !== null && runner.instance.instance === app.instance ? { ...runner, instance: app } : runner,
    });
  } catch {
    // A locked Space or a busy store answers later; the card keeps its last state.
  }
}

/** Keep one channel message's app card in step: read once when the row shows. */
export function useChannelApp(roomId: string, channelId: string, operationId: string, isApp: boolean): WebxdcChannelInstance | null | undefined {
  const accountId = useWebxdcStore((state) => state.accountId);
  const app = useWebxdcStore((state) => state.channelApps.get(operationId));
  useEffect(() => {
    if (accountId !== null && isApp) void refreshChannelApp(roomId, channelId, operationId);
  }, [accountId, roomId, channelId, operationId, isApp]);
  return app;
}

/** Read the chat's instances again, whichever kind of chat it is. */
export async function refreshWebxdcChat(chat: WebxdcChat, instance: WebxdcAnyInstance): Promise<void> {
  if (chat.kind === "dm") return refreshWebxdcInstances(chat.peerAccountId);
  if ("operationId" in instance) return refreshChannelApp(chat.roomId, chat.channelId, instance.operationId);
}

/** The instance App info shows: the chat's listed one, else the running one. */
export function webxdcInfoInstance(state: WebxdcState): WebxdcAnyInstance | undefined {
  const info = state.info;
  if (info === null) return undefined;
  const listed = info.chat.kind === "dm"
    ? state.instances.get(info.chat.peerAccountId)?.find((item) => item.instance === info.instance)
    : [...state.channelApps.values()].find((item) => item !== null && item.instance === info.instance) ?? undefined;
  return listed ?? (state.runner?.instance.instance === info.instance ? state.runner.instance : undefined);
}

/** The `.xdc` messages a page shows, as one key: a new one means the host may hold a new instance. */
export function webxdcMessageKey(history: ReadonlyArray<{ deliveryId: string; attachments: ReadonlyArray<{ fileName: string }> }>): string {
  return history
    .filter((message) => message.attachments.some((file) => file.fileName.toLowerCase().endsWith(".xdc")))
    .map((message) => message.deliveryId)
    .join(",");
}

/**
 * Keep one conversation's instances in step with its timeline: read once when it opens, and again
 * whenever a `.xdc` message appears in the page.
 */
export function useWebxdcConversation(
  peerAccountId: string,
  history: ReadonlyArray<{ deliveryId: string; attachments: ReadonlyArray<{ fileName: string }> }>,
): void {
  const key = webxdcMessageKey(history);
  const accountId = useWebxdcStore((state) => state.accountId);
  useEffect(() => {
    if (accountId !== null) void refreshWebxdcInstances(peerAccountId);
  }, [accountId, peerAccountId, key]);
}

/** The instance a DM message carries, when the host holds one for it. */
export function instanceForMessage(
  state: Pick<WebxdcState, "instances">,
  peerAccountId: string,
  deliveryId: string,
): WebxdcInstance | undefined {
  return state.instances.get(peerAccountId)?.find((instance) => instance.deliveryId === deliveryId);
}

/** Start an app in the pane (the pane measures its box, then the open runs). */
export function requestWebxdcOpen(request: Omit<WebxdcRunner, "phase" | "errorCode" | "attempt">): void {
  webxdcStore.setState({ runner: { ...request, phase: "opening", errorCode: null, attempt: 0 } });
}

export function setWebxdcRunnerPhase(instance: string, phase: WebxdcRunnerPhase, errorCode: string | null = null): void {
  const runner = webxdcStore.getState().runner;
  if (runner === null || runner.instance.instance !== instance) return;
  webxdcStore.setState({ runner: { ...runner, phase, errorCode } });
}

export function retryWebxdcOpen(): void {
  const runner = webxdcStore.getState().runner;
  if (runner === null) return;
  webxdcStore.setState({ runner: { ...runner, phase: "opening", errorCode: null, attempt: runner.attempt + 1 } });
}

/** The pane is gone: the host view is closed by the caller. */
export function clearWebxdcRunner(): void {
  const runner = webxdcStore.getState().runner;
  webxdcStore.setState({ runner: null });
  if (runner !== null) void refreshWebxdcChat(runner.chat, runner.instance);
}

export function openWebxdcInfo(instance: string, chat: WebxdcChat, addedBy: string): void {
  webxdcStore.setState({ info: { instance, chat, addedBy } });
}

export function closeWebxdcInfo(): void {
  webxdcStore.setState({ info: null });
}

export function openWebxdcAdd(chat: WebxdcChat): void {
  webxdcStore.setState({ addTo: chat });
}

export function closeWebxdcAdd(): void {
  webxdcStore.setState({ addTo: null });
}
