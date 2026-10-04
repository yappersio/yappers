import type { ContactPresenceSnapshot } from "../../bridge/contactPresenceBridge";
import type { SessionIdentity } from "../../state/session/currentSession";
export interface ContactPresenceQueryState { snapshot: ContactPresenceSnapshot | null; pending: boolean }
export const presenceBindingKey = (binding: SessionIdentity) => JSON.stringify([binding.accountId, binding.localDeviceId, binding.localDeviceGeneration]);
export function createContactPresenceQuery(binding: SessionIdentity, deps: {
  read(binding: SessionIdentity): Promise<ContactPresenceSnapshot>;
  identity(): string | null;
  subscribeIdentity(listener: () => void): () => void;
}) {
  const key = presenceBindingKey(binding);
  let state: ContactPresenceQueryState = { snapshot: null, pending: false };
  let active = false, started = false, epoch = 0;
  let pending: object | null = null, unsubscribe: (() => void) | null = null;
  const listeners = new Set<() => void>();
  const publish = (value: ContactPresenceQueryState) => { state = value; for (const listener of listeners) listener(); };
  async function refresh() {
    if (!started || !active || pending !== null || deps.identity() !== key) return;
    const ticket = { epoch }; pending = ticket;
    publish({ ...state, pending: true });
    try {
      const snapshot = await deps.read(binding);
      if (started && active && pending === ticket && epoch === ticket.epoch && deps.identity() === key) publish({ snapshot, pending: false });
    } catch {
      if (pending === ticket && epoch === ticket.epoch) publish({ snapshot: null, pending: false });
    } finally { if (pending === ticket) pending = null; }
  }
  function identityChanged() {
    const valid = deps.identity() === key;
    if (valid === active) return;
    active = valid; epoch += 1; pending = null;
    publish({ snapshot: null, pending: false });
    if (valid) void refresh();
  }
  return { getSnapshot: () => state,
    subscribe(listener: () => void) { listeners.add(listener); return () => { listeners.delete(listener); }; }, refresh,
    start() { if (started) return; started = true; unsubscribe = deps.subscribeIdentity(identityChanged); identityChanged(); },
    stop() { started = false; active = false; epoch += 1; pending = null; unsubscribe?.(); unsubscribe = null; publish({ snapshot: null, pending: false }); },
  };
}
