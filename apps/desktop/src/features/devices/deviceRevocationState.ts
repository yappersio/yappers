import { useSyncExternalStore } from "react";
import { currentDeviceRevocation, listenDeviceRevocation, type CurrentDeviceRevocation } from "../../bridge/deviceRevocationBridge";
import { matchesSessionIdentity } from "../../bridge/sessionBinding";
import { currentSessions, type CurrentSession } from "../../state/session/currentSession";
import { canonicalStore, type CanonicalState } from "../../state/canonical/canonicalStore";
import { listenForInvalidations } from "../../bridge/stateEvents";

export function deviceAuthorityFingerprint(state: CanonicalState): string {
  const load = state.loadState;
  if (load.kind !== "ready" || load.snapshot.account.state !== "ready") return "unavailable";
  const { account, backend } = load.snapshot;
  return JSON.stringify([account.accountId, account.deviceId, account.deviceGeneration, account.devices.manifestId,
    account.devices.items.map((device) => [device.deviceId, device.deviceGeneration, device.status, device.isLocal]).sort(),
    backend.network.state]);
}
export function subscribeDeviceAuthorityChanges(listener: () => void, deps = {
  session: currentSessions.getSnapshot, subscribeSession: currentSessions.subscribe,
  canonical: canonicalStore.getState, subscribeCanonical: canonicalStore.subscribe,
}) {
  let session = deps.session(), fingerprint = deviceAuthorityFingerprint(deps.canonical());
  let lastFailure: string | null = null;
  const changed = () => {
    const next = deps.session(), canonical = deps.canonical(), nextFingerprint = deviceAuthorityFingerprint(canonical);
    const failure = canonical.refreshState.kind === "error" ? canonical.refreshState.code : lastFailure;
    if (next === session && nextFingerprint === fingerprint && failure === lastFailure) return;
    session = next; fingerprint = nextFingerprint; lastFailure = failure; listener();
  };
  const identity = deps.subscribeSession(changed), snapshot = deps.subscribeCanonical(changed);
  return () => { identity(); snapshot(); };
}

export function createDeviceRevocationState(deps: {
  session(): CurrentSession | null;
  subscribeSession(listener: () => void): () => void;
  read(session: CurrentSession): Promise<CurrentDeviceRevocation>;
  listen(listener: (status: CurrentDeviceRevocation) => void): Promise<() => void>;
  listenInvalidations?(listener: () => void): Promise<() => void>;
}) {
  let status: CurrentDeviceRevocation | null = null, session: CurrentSession | null = null;
  let active = false, epoch = 0, lifetime = 0, flight = false, again = false, attaching = false;
  let stopSession: (() => void) | null = null, stopEvents: (() => void) | null = null;
  let notify: ((status: CurrentDeviceRevocation) => void) | null = null;
  const notified = new Set<string>(), listeners = new Set<() => void>();
  const publish = (next: CurrentDeviceRevocation | null) => { status = next; for (const listener of listeners) listener(); };
  function land(next: CurrentDeviceRevocation) {
    if (!active || session === null || !session.current() || !matchesSessionIdentity(next, session)) return;
    if (status !== null && (BigInt(next.sessionId) < BigInt(status.sessionId) ||
      (next.sessionId === status.sessionId && BigInt(next.networkGeneration) < BigInt(status.networkGeneration)))) return;
    publish(next);
    const key = `${next.accountId}:${next.localDeviceId}:${next.localDeviceGeneration}:${next.sessionId}`;
    if (!next.revoked) { notified.delete(key); return; }
    if (!notified.has(key)) {
      notified.add(key); if (notified.size > 64) notified.delete(notified.values().next().value!);
      notify?.(next);
    }
  }
  async function read() {
    if (!active || session === null || !session.current()) return;
    if (stopEvents === null) { void attach(); return; }
    if (flight) { again = true; return; }
    flight = true; const mine = epoch, owner = session;
    try { const next = await deps.read(owner); if (mine === epoch && owner.current()) land(next); }
    catch { /* A missed event/read never invents or clears a proven revocation. */ }
    finally { flight = false; if (again) { again = false; void read(); } }
  }
  function changed() {
    const next = deps.session();
    if (next === session) { epoch += 1; void read(); return; }
    session = next; epoch += 1; publish(null); void read();
  }
  async function attach() {
    if (!active || attaching || stopEvents !== null) return;
    attaching = true; const run = lifetime;
    try {
      const subscriptions = await Promise.allSettled([deps.listen((next) => {
        // Events wake a fresh read; an old event cannot become current proof after an ABA.
        if (active && run === lifetime && session !== null && matchesSessionIdentity(next, session)) { epoch += 1; void read(); }
      }), deps.listenInvalidations?.(() => { if (active && run === lifetime) { epoch += 1; void read(); } }) ?? Promise.resolve(() => {})]);
      const stops = subscriptions.flatMap((result) => result.status === "fulfilled" ? [result.value] : []);
      const stop = () => { for (const cleanup of stops) cleanup(); };
      if (subscriptions.some((result) => result.status === "rejected")) { stop(); throw new Error("Revocation listener unavailable"); }
      if (!active || run !== lifetime) { stop(); return; }
      stopEvents = stop; attaching = false; void read();
    } catch { if (run === lifetime) attaching = false; }
  }
  return {
    getSnapshot: () => status,
    subscribe(listener: () => void) { listeners.add(listener); return () => { listeners.delete(listener); }; },
    start(onRevoked: (status: CurrentDeviceRevocation) => void) {
      if (active) return;
      active = true; notify = onRevoked; lifetime += 1; epoch += 1;
      stopSession = deps.subscribeSession(changed); session = deps.session(); publish(null);
      void attach();
    },
    stop() { active = false; epoch += 1; lifetime += 1; attaching = false; again = false; session = null; notify = null;
      stopSession?.(); stopEvents?.(); stopSession = null; stopEvents = null; publish(null); },
    refresh: read,
  };
}
export const deviceRevocationState = createDeviceRevocationState({ session: currentSessions.getSnapshot,
  subscribeSession: subscribeDeviceAuthorityChanges, read: currentDeviceRevocation, listen: listenDeviceRevocation,
  listenInvalidations(listener) {
    return listenForInvalidations((event) => {
      const current = currentSessions.getSnapshot();
      if (current === null || (event.accountId !== null && event.accountId !== current.accountId)) return;
      if (event.full || event.scopes.some((scope) => scope.kind === "account")) listener();
    });
  },
});
export function useDeviceRevocation() {
  return useSyncExternalStore(deviceRevocationState.subscribe, deviceRevocationState.getSnapshot, deviceRevocationState.getSnapshot);
}
