// Mini apps as the UI holds them (note 33, S4): the platform's answer, each open conversation's
// instances (read from the host, never from a message body), the one runner a window may have,
// and which App info or Add app dialog is open. The host owns the instance rows, the bundle and
// the native view; this store only says what the chrome shows.

import { useEffect } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import type { DmAttachmentSnapshot } from "../../bridge/backend";
import { webxdcInstances, webxdcPlatformStatus, type WebxdcInstance } from "../../bridge/webxdcBridge";

/** The conversation an instance lives in, as the chrome names it. */
export interface WebxdcChat {
  kind: "dm";
  peerAccountId: string;
  name: string;
}

export type WebxdcRunnerPhase = "opening" | "open" | "failed";

export interface WebxdcRunner {
  instance: WebxdcInstance;
  chat: WebxdcChat;
  selfName: string;
  /** The bundle's file in its DM: fetched first when it is not on this device. */
  bundle: DmAttachmentSnapshot;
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
  runner: WebxdcRunner | null;
  info: { instance: string; chat: WebxdcChat } | null;
  addTo: WebxdcChat | null;
}

const EMPTY: Omit<WebxdcState, "accountId"> = {
  available: null,
  instances: new Map(),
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
  webxdcStore.setState({ accountId, ...EMPTY, instances: new Map() });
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
  if (runner !== null) void refreshWebxdcInstances(runner.chat.peerAccountId);
}

export function openWebxdcInfo(instance: string, chat: WebxdcChat): void {
  webxdcStore.setState({ info: { instance, chat } });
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
