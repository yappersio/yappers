import type { ConnectedPeerBinding, ConnectedPeersSnapshot } from "../../bridge/connectedPeersBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { connectedBindingKey } from "./connectedPeersModel";

export interface ConnectedPeersQueryState {
  status: "idle" | "loading" | "ready" | "error" | "degraded";
  snapshot: ConnectedPeersSnapshot | null;
  /**
   * A read the reader asked for (Refresh) is in flight. The background poll never sets it, so it
   * neither announces itself nor clears a shown failure every few seconds (review R3-04).
   */
  refreshing: boolean;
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
  let state: ConnectedPeersQueryState = { status: "idle", snapshot: null, refreshing: false, errorCode: null };
  const listeners = new Set<() => void>();
  let started = false, active = false, epoch = 0, request = 0;
  let pending: { epoch: number; request: number } | null = null;
  let unsubscribe: (() => void) | null = null;
  const publish = (next: ConnectedPeersQueryState) => { state = next; for (const listener of listeners) listener(); };
  const current = (ticket: { epoch: number; request: number }) => started && active &&
    deps.identity() === key && pending === ticket && ticket.epoch === epoch;
  /** A background poll by default; `manual` for the reader's Refresh, which joins a running read. */
  async function refresh(manual = false) {
    if (!started || !active || deps.identity() !== key || deps.visible?.() === false) return;
    if (pending !== null) {
      if (manual && !state.refreshing) publish({ ...state, refreshing: true, errorCode: null });
      return;
    }
    const ticket = { epoch, request: ++request }; pending = ticket;
    const status = state.snapshot === null ? "loading" : "ready", errorCode = manual ? null : state.errorCode;
    // A background poll over a shown reading changes nothing on screen until it answers.
    if (status !== state.status || manual !== state.refreshing || errorCode !== state.errorCode) {
      publish({ ...state, status, refreshing: manual, errorCode });
    }
    try {
      const start = performance.now();
      const snapshot = await deps.read(binding);
      if (state.snapshot === null) console.info("Device map snapshot IPC ms", performance.now() - start);
      if (!current(ticket)) return;
      publish({ status: "ready", snapshot, refreshing: false, errorCode: null });
    } catch (error) {
      if (!current(ticket)) return;
      publish({ ...state, status: state.snapshot === null ? "error" : "degraded", refreshing: false,
        errorCode: commandErrorCode(error) });
    } finally {
      if (pending === ticket) pending = null;
    }
  }
  function identityChanged() {
    const valid = deps.identity() === key;
    if (valid === active) return;
    active = valid; epoch += 1; pending = null;
    publish({ status: "idle", snapshot: null, refreshing: false, errorCode: null });
    if (valid) void refresh();
  }
  return {
    getSnapshot: () => state,
    subscribe(listener: () => void) { listeners.add(listener); return () => { listeners.delete(listener); }; },
    start() { if (started) return; started = true; unsubscribe = deps.subscribeIdentity(identityChanged); identityChanged(); },
    stop() { started = false; active = false; epoch += 1; pending = null; unsubscribe?.(); unsubscribe = null;
      publish({ status: "idle", snapshot: null, refreshing: false, errorCode: null }); },
    refresh,
  };
}
