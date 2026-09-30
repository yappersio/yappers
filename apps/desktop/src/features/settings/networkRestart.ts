// The warning before a settings change restarts the network (test round 1, T39; owner
// 2026-09-29: when the device is busy, ask first). A new mailbox or relay applies at a network
// start, so a running network stops and starts again, and a voice call or a file transfer on it
// ends. The mailbox and network sections apply their changes through `applyBehindRestartWarning`:
// while the network runs, the shared confirm names what is interrupted (a call in progress
// first) and the change is applied while that dialog stays open; what was asked is checked
// again when the person accepts. Everything it reads comes in through `RestartGuard`, so the
// tests run it on fakes; `useNetworkRestartGuard` wires the real stores.

import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { useConfirm, type Confirm } from "../../shared/ui/overlay/useConfirm";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { dmCallHoldsSlot } from "../messages/calls/dmCallModel";
import { dmCallStore } from "../messages/calls/dmCallStore";
import { scopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";

/** Whether the network runs now, so applying a change to it restarts it. */
export function networkRunningNow(): boolean {
  const { loadState } = canonicalStore.getState();
  return loadState.kind === "ready" && loadState.snapshot.backend.network.state === "ready";
}

/** Whether this device is in a call now: a Space voice channel, or a DM call holding its slot. */
export function inCallNow(): boolean {
  const call = dmCallStore.getState().state.call;
  return (
    scopedVoiceStore.getState().voice?.channel != null ||
    (call !== null && dmCallHoldsSlot(call))
  );
}

/** What the warning reads and asks through. */
export interface RestartGuard {
  /** The network runs now; only then does applying restart it. */
  running(): boolean;
  /** This device is in a call now. */
  inCall(): boolean;
  confirm: Confirm;
  text: MessageCatalog["network"];
}

export type GuardedApply<T> =
  | { status: "done"; value: T }
  /** The person declined the restart. */
  | { status: "declined" }
  /** The page moved on while the person decided, or the settings it showed changed. */
  | { status: "stale" };

/**
 * Runs `apply`, asking first when it would restart the network: `restarts` says whether the
 * change does anything to a running network, and the network must run for the question to
 * matter. `current` says the page still shows what was asked; it is checked when the person
 * accepts, and a page that moved on applies nothing.
 */
export async function applyBehindRestartWarning<T>(
  guard: RestartGuard,
  restarts: boolean,
  current: () => boolean,
  apply: () => Promise<T>,
): Promise<GuardedApply<T>> {
  if (!restarts || !guard.running()) return { status: "done", value: await apply() };
  const { text } = guard;
  const result = await guard.confirm<{ value: T }>({
    title: text.restartTitle,
    description: guard.inCall() ? text.restartInCallDescription : text.restartDescription,
    confirmLabel: text.restartConfirm,
    tone: "neutral",
    target: { key: "network-restart", isCurrent: current, invalidatedMessage: text.restartStale },
    action: async () => {
      if (!current()) return { ok: false, message: text.restartStale };
      return { ok: true, value: { value: await apply() } };
    },
  });
  switch (result.status) {
    case "confirmed":
      return result.value === undefined
        ? { status: "stale" }
        : { status: "done", value: result.value.value };
    case "cancelled":
      return { status: "declined" };
    case "invalidated":
      return { status: "stale" };
  }
}

/**
 * Lets one task run at a time: a call made while another runs starts nothing and answers
 * `undefined` (a double click, or Enter pressed twice, while the question or the apply is under
 * way). The next call runs once the task ended, however it ended.
 */
export function singleFlight(): <T>(task: () => Promise<T>) => Promise<T | undefined> {
  let running = false;
  return async (task) => {
    if (running) return undefined;
    running = true;
    try {
      return await task();
    } finally {
      running = false;
    }
  };
}

/** The guard on the real stores, the shared confirm and the current language. */
export function useNetworkRestartGuard(): RestartGuard {
  const confirm = useConfirm();
  const { messages } = useI18n();
  return { running: networkRunningNow, inCall: inCallNow, confirm, text: messages.network };
}
