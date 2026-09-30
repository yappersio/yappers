// The shell-level owner of DM voice calls (test round 1, wave 3), mounted by `DesktopShell` so a
// ring is heard and answered on every route, not only in the conversation with the caller. Per
// account it activates `dmCallStore` and `dmCallLogStore`, subscribes to the three call events
// and reads the call state once the subscriptions stand: `dm-call-changed` carries the whole
// state, `dm-call-incoming` raises the system notification of a ring, and `dm-call-ended` grows
// the conversation's call lines and, for the outcomes the person would otherwise not learn of,
// raises a quiet notice. The ringer follows the call's stage. It also reads the state again when
// the window is shown or focused, so a missed event never leaves a stale panel behind.
//
// `createDmCallOwner` takes its listeners and outputs the way `createScopedVoiceOwner` does, so
// its start, stop and event routing are testable without the Tauri event system.

import type {
  DmCallIncoming,
  DmCallLogEntry,
  DmCallState,
} from "../../../bridge/dmCallsBridge";
import type { NotificationPreferences } from "../../../app/notifications/notificationPreferences";
import type { OsNotifier } from "../../../app/notifications/osNotifier";
import type { MessageCatalog } from "../../../i18n/types";

import {
  dmCallNoticeText,
  incomingCallNotice,
  incomingCallToast,
  type DmCallRinger,
} from "./dmCallAlerts";
import { dmCallEndNotice, dmCallStage } from "./dmCallModel";
import { recordDmCallEnded, type DmCallLogStore } from "./dmCallLogStore";
import { nextDmCallGeneration, type DmCallStore } from "./dmCallStore";

export interface DmCallOwnerDependencies {
  store: DmCallStore;
  logStore: DmCallLogStore;
  listenChanged(onChanged: (state: DmCallState) => void): Promise<() => void>;
  listenIncoming(onIncoming: (ring: DmCallIncoming) => void): Promise<() => void>;
  listenEnded(onEnded: (entry: DmCallLogEntry) => void): Promise<() => void>;
  /** Reads the call state again into the store. */
  refresh(): Promise<void>;
  ringer: DmCallRinger;
  notifier: OsNotifier;
  preferences(): NotificationPreferences;
  /** The window is focused and visible: the person can see the card. */
  attended(): boolean;
  messages(): MessageCatalog;
  peerName(accountId: string): string;
  /** A quiet notice (a toast). */
  notify(notice: { tone: "info" | "warning"; title: string; dedupeKey: string }): void;
  /** Calls `handler` each time the window is shown or focused; returns the removal. */
  onShown(handler: () => void): () => void;
}

export interface DmCallOwner {
  start(accountId: string): void;
  stop(): void;
}

export function createDmCallOwner(deps: DmCallOwnerDependencies): DmCallOwner {
  let unlisteners: (() => void)[] = [];
  let generation = 0;

  function stop() {
    generation += 1;
    for (const unlisten of unlisteners) unlisten();
    unlisteners = [];
    deps.ringer.stop();
    deps.store.getState().activateAccount(null);
    deps.logStore.getState().activateAccount(null);
  }

  function handleIncoming(ring: DmCallIncoming) {
    const preferences = deps.preferences();
    if (!incomingCallToast(preferences, deps.attended())) return;
    deps.notifier.show(
      incomingCallNotice(
        deps.messages().calls,
        deps.peerName(ring.peerAccountId),
        preferences.showContent,
      ),
    );
  }

  function handleEnded(entry: DmCallLogEntry) {
    recordDmCallEnded(deps.logStore, entry);
    const kind = dmCallEndNotice(entry);
    if (kind === null) return;
    deps.notify({
      tone: kind === "failed" ? "warning" : "info",
      title: dmCallNoticeText(deps.messages().calls, kind, deps.peerName(entry.peerAccountId)),
      dedupeKey: `dm-call:${entry.callId}`,
    });
  }

  function start(accountId: string) {
    stop();
    const runGeneration = generation;
    const active = () => generation === runGeneration;
    const { store } = deps;
    store.getState().activateAccount(accountId);
    deps.logStore.getState().activateAccount(accountId);

    function keep(subscription: Promise<() => void>): Promise<void> {
      return subscription.then((unlisten) => {
        if (active()) unlisteners.push(unlisten);
        else unlisten();
      });
    }

    const stage = () => {
      const call = store.getState().state.call;
      return call === null ? null : dmCallStage(call);
    };
    unlisteners.push(store.subscribe(() => deps.ringer.follow(stage())));
    unlisteners.push(
      deps.onShown(() => {
        if (active()) void deps.refresh();
      }),
    );

    void Promise.allSettled([
      keep(
        deps.listenChanged((state) => {
          if (active()) store.getState().applyState(nextDmCallGeneration(), state);
        }),
      ),
      keep(
        deps.listenIncoming((ring) => {
          if (active()) handleIncoming(ring);
        }),
      ),
      keep(
        deps.listenEnded((entry) => {
          if (active()) handleEnded(entry);
        }),
      ),
    ]).then(() => {
      if (active()) void deps.refresh();
    });
  }

  return { start, stop };
}
