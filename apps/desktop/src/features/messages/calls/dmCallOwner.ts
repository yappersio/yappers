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
  DmCallEnded,
  DmCallOwner as DmCallSourceOwner,
  DmCallState,
  DmCallLogEntry,
} from "../../../bridge/dmCallsBridge";
import { dmCallOwnerKey } from "../../../bridge/dmCallsBridge";
import type { NotificationPreferences } from "../../../app/notifications/notificationPreferences";
import type { OsNotifier } from "../../../app/notifications/osNotifier";
import type { MessageCatalog } from "../../../i18n/types";

import {
  dmCallNoticeText,
  incomingCallNotice,
  incomingCallToast,
  type DmCallRinger,
} from "./dmCallAlerts";
import { dmCallEndNotice, dmCallStage, isRingingOut } from "./dmCallModel";
import { recordDmCallEnded, type DmCallLogStore } from "./dmCallLogStore";
import { nextDmCallGeneration, type DmCallStore } from "./dmCallStore";

export interface DmCallOwnerDependencies {
  store: DmCallStore;
  logStore: DmCallLogStore;
  listenChanged(onChanged: (state: DmCallState) => void): Promise<() => void>;
  listenIncoming(onIncoming: (ring: DmCallIncoming) => void): Promise<() => void>;
  listenEnded(onEnded: (entry: DmCallEnded) => void): Promise<() => void>;
  /** Reads the call state again into the store. */
  refresh(): Promise<void>;
  ringer: DmCallRinger;
  /** The friend this device was ringing rings it instead: both called at once (`video`: as here). */
  crossed?(ring: { callId: string; video: boolean }): void;
  notifier: OsNotifier;
  preferences(): NotificationPreferences;
  /** The window is focused and visible: the person can see the card. */
  attended(): boolean;
  messages(): MessageCatalog;
  peerName(accountId: string): string;
  missed?(entry: DmCallLogEntry): void;
  /** A quiet notice (a toast). */
  notify(notice: { tone: "info" | "warning"; title: string; dedupeKey: string }): void;
  /** Calls `handler` each time the window is shown or focused; returns the removal. */
  onShown(handler: () => void): () => void;
}

export interface DmCallOwner {
  start(accountId: string, ownership?: { current(): boolean; accepts(owner: DmCallSourceOwner): boolean; locked?: boolean }): void;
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

  function handleIncoming(ring: DmCallIncoming, locked = false) {
    const preferences = deps.preferences();
    if (!incomingCallToast(preferences, deps.attended())) return;
    deps.notifier.show(
      incomingCallNotice(
        deps.messages().calls,
        deps.peerName(ring.peerAccountId),
        preferences.showContent && !locked,
        ring.video,
      ),
    );
  }

  function handleEnded({ entry, reason }: DmCallEnded) {
    recordDmCallEnded(deps.logStore, entry);
    if (reason === "peer_needs_update") {
      deps.notify({ tone: "warning", title: deps.messages().calls.peerNeedsUpdate(deps.peerName(entry.peerAccountId)), dedupeKey: `dm-call:${entry.callId}` });
      return;
    }
    if (reason !== null) {
      deps.notify({ tone: "warning", title: deps.messages().calls.authorizationEnded[reason], dedupeKey: `dm-call:${entry.callId}` });
      return;
    }
    const kind = dmCallEndNotice(entry);
    if (kind === null) return;
    if (kind === "missed" && deps.missed) return;
    deps.notify({
      tone: kind === "failed" ? "warning" : "info",
      title: dmCallNoticeText(deps.messages().calls, kind, deps.peerName(entry.peerAccountId),
        entry.video),
      dedupeKey: `dm-call:${entry.callId}`,
    });
  }

  function start(accountId: string, ownership: { current(): boolean; accepts(owner: DmCallSourceOwner): boolean; locked?: boolean } =
    { current: () => true, accepts: (owner: DmCallSourceOwner) => owner.accountId === accountId }) {
    const previous = deps.store.getState();
    const preserved = previous.accountId === accountId && previous.state.owner !== null &&
      ownership.accepts(previous.state.owner) ? previous.state : null;
    stop();
    const runGeneration = generation;
    const active = () => generation === runGeneration && ownership.current();
    const { store } = deps;
    store.getState().activateAccount(accountId, active, ownership.accepts);
    // Preserve the anonymous lock-screen chip, but do not track old notices until a fresh event/read.
    // The call goes on across the lock, so the mute it had before deafening comes along with it.
    if (preserved !== null) {
      store.getState().applyState(nextDmCallGeneration(), preserved);
      if (preserved.call !== null) {
        store.getState().setMutedBeforeDeafen(previous.mutedBeforeDeafen);
      }
    }
    deps.logStore.getState().activateAccount(accountId);
    const tracked = new Set<string>(), ended = new Set<string>();
    const pendingEnds = new Map<string, DmCallEnded>();
    let lastReceipt: string | null = null;
    let newestAttachment = BigInt(preserved?.owner?.callSession ?? "0");
    const currentAttachment = (owner: DmCallSourceOwner) => {
      if (!ownership.accepts(owner) || BigInt(owner.callSession) < newestAttachment) return false;
      newestAttachment = BigInt(owner.callSession); return true;
    };
    const key = (owner: DmCallSourceOwner, callId: string) => `${dmCallOwnerKey(owner)}:${callId}`;
    function track(owner: DmCallSourceOwner, callId: string) {
      const id = key(owner, callId); tracked.add(id);
      if (tracked.size > 64) tracked.delete(tracked.values().next().value!);
    }
    function finish(event: DmCallEnded) {
      const id = key(event.owner, event.entry.callId);
      if (!tracked.has(id) || ended.has(id)) return;
      ended.add(id); if (ended.size > 64) ended.delete(ended.values().next().value!);
      if (dmCallEndNotice(event.entry) === "missed") deps.missed?.(event.entry);
      if (ownership.locked) recordDmCallEnded(deps.logStore, event.entry);
      else handleEnded(event);
    }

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
    unlisteners.push(store.subscribe(() => {
      if (!active()) return;
      const session = store.getState(), state = session.state;
      if (session.initiated !== null && ownership.accepts(session.initiated.owner)) {
        const receipt = key(session.initiated.owner, session.initiated.callId);
        if (receipt !== lastReceipt) {
          lastReceipt = receipt;
          track(session.initiated.owner, session.initiated.callId);
          const event = pendingEnds.get(receipt); pendingEnds.delete(receipt);
          if (event !== undefined) finish(event);
        }
      }
      if (session.pending !== "start") pendingEnds.clear();
      if (state.owner !== null && currentAttachment(state.owner) && state.call !== null) track(state.owner, state.call.callId);
      deps.ringer.follow(stage());
    }));
    unlisteners.push(
      deps.onShown(() => {
        if (active()) void deps.refresh();
      }),
    );

    void Promise.allSettled([
      keep(
        deps.listenChanged((state) => {
          if (!active()) return;
          if (state.owner === null) { void deps.refresh(); return; }
          if (!currentAttachment(state.owner)) return;
          const before = store.getState().state.call, now = state.call;
          store.getState().applyState(nextDmCallGeneration(), state);
          if (before !== null && now !== null && before.callId !== now.callId &&
            before.peerAccountId === now.peerAccountId && isRingingOut(dmCallStage(before)) &&
            dmCallStage(now) === "incoming") {
            deps.crossed?.({ callId: now.callId, video: before.video });
          }
        }),
      ),
      keep(
        deps.listenIncoming((ring) => {
          if (active() && currentAttachment(ring.owner)) { track(ring.owner, ring.callId); handleIncoming(ring, ownership.locked); }
        }),
      ),
      keep(
        deps.listenEnded((event) => {
          if (!active() || !ownership.accepts(event.owner)) return;
          const id = key(event.owner, event.entry.callId);
          // A ring refused busy never becomes the current call, so nothing tracked it: it is taken
          // only from the attachment this run already knows to be current.
          if (!tracked.has(id) && event.entry.direction === "incoming" && event.entry.outcome === "busy" &&
            newestAttachment !== 0n && BigInt(event.owner.callSession) === newestAttachment) {
            track(event.owner, event.entry.callId);
          }
          if (!tracked.has(id)) {
            const session = store.getState();
            if (session.pending === "start" && session.pendingOwner !== null && event.entry.direction === "outgoing" &&
              dmCallOwnerKey(session.pendingOwner) === dmCallOwnerKey(event.owner)) {
              pendingEnds.set(id, event);
              if (pendingEnds.size > 64) pendingEnds.delete(pendingEnds.keys().next().value!);
            }
            return;
          }
          finish(event);
        }),
      ),
    ]).then(() => {
      if (active()) void deps.refresh();
    });
  }

  return { start, stop };
}
