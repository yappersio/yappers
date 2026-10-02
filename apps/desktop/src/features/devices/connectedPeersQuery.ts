import type { ConnectedPeerBinding, ConnectedPeersSnapshot } from "../../bridge/connectedPeersBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { connectedBindingKey } from "./connectedPeersModel";

export interface ConnectedPeersQueryState {
  status: "idle" | "loading" | "ready" | "error" | "degraded";
  snapshot: ConnectedPeersSnapshot | null;
  pending: boolean;
  errorCode: string | null;
}
export interface ConnectedPeersQueryDependencies {
  read(binding: ConnectedPeerBinding): Promise<ConnectedPeersSnapshot>;
  identity(): string | null;
  subscribeIdentity(listener: () => void): () => void;
  visible?(): boolean;
}

/** Subscription epochs see even A→B→A transitions coalesced before React renders. */
export function createConnectedPeersQuery(binding: ConnectedPeerBinding, deps: ConnectedPeersQueryDependencies) {
  const key = connectedBindingKey(binding);
  let state: ConnectedPeersQueryState = { status: "idle", snapshot: null, pending: false, errorCode: null };
  const listeners = new Set<() => void>();
  let started = false, active = false, epoch = 0, request = 0;
  let pending: { epoch: number; request: number } | null = null;
  let unsubscribe: (() => void) | null = null;
  const publish = (next: ConnectedPeersQueryState) => { state = next; for (const listener of listeners) listener(); };
  const current = (ticket: { epoch: number; request: number }) => started && active &&
    deps.identity() === key && pending === ticket && ticket.epoch === epoch;
  async function refresh() {
    if (!started || !active || deps.identity() !== key || pending !== null || deps.visible?.() === false) return;
    const ticket = { epoch, request: ++request }; pending = ticket;
    publish({ ...state, status: state.snapshot === null ? "loading" : "ready", pending: true, errorCode: null });
    try {
      const snapshot = await deps.read(binding);
      if (!current(ticket)) return;
      publish({ status: "ready", snapshot, pending: false, errorCode: null });
    } catch (error) {
      if (!current(ticket)) return;
      publish({ ...state, status: state.snapshot === null ? "error" : "degraded", pending: false,
        errorCode: commandErrorCode(error) });
    } finally {
      if (pending === ticket) pending = null;
    }
  }
  function identityChanged() {
    const valid = deps.identity() === key;
    if (valid === active) return;
    active = valid; epoch += 1; pending = null;
    publish({ status: "idle", snapshot: null, pending: false, errorCode: null });
    if (valid) void refresh();
  }
  return {
    getSnapshot: () => state,
    subscribe(listener: () => void) { listeners.add(listener); return () => { listeners.delete(listener); }; },
    start() { if (started) return; started = true; unsubscribe = deps.subscribeIdentity(identityChanged); identityChanged(); },
    stop() { started = false; active = false; epoch += 1; pending = null; unsubscribe?.(); unsubscribe = null;
      publish({ status: "idle", snapshot: null, pending: false, errorCode: null }); },
    refresh,
  };
}
