import type { ContactPresenceSnapshot } from "../../bridge/contactPresenceBridge";
import type { SessionIdentity } from "../../state/session/currentSession";

/** The last good reading, and whether it is too old to show (no good read for a while). */
export interface ContactPresenceQueryState { snapshot: ContactPresenceSnapshot | null; stale: boolean }

/** A reading stays shown until reads have failed for this long since the last good one. */
export const PRESENCE_STALE_AFTER_MS = 10_000;

export const presenceBindingKey = (binding: SessionIdentity) => JSON.stringify([binding.accountId, binding.localDeviceId, binding.localDeviceGeneration]);

/** Whether two readings show the same people (the capture time alone changes nothing on screen). */
function samePeople(a: ContactPresenceSnapshot, b: ContactPresenceSnapshot): boolean {
  return a.partial === b.partial && a.people.length === b.people.length && a.people.every((row, index) => {
    const other = b.people[index];
    return row.accountId === other.accountId && row.state === other.state && row.hidden === other.hidden &&
      row.lastSeenMs === other.lastSeenMs;
  });
}

/**
 * One reader's presence lane. It publishes only when what it shows changes: a reading with other
 * people or states, or the reading turning stale. A failed read keeps the last good reading until
 * no read has succeeded for `PRESENCE_STALE_AFTER_MS`; a paused lane (hidden window) keeps it as
 * is. A change of reader clears it at once.
 */
export function createContactPresenceQuery(binding: SessionIdentity, deps: {
  read(binding: SessionIdentity): Promise<ContactPresenceSnapshot>;
  identity(): string | null;
  subscribeIdentity(listener: () => void): () => void;
  now?(): number;
}) {
  const key = presenceBindingKey(binding);
  const now = deps.now ?? Date.now;
  const empty: ContactPresenceQueryState = { snapshot: null, stale: false };
  let state = empty;
  let goodAtMs = 0;
  let active = false, started = false, epoch = 0;
  let pending: object | null = null, unsubscribe: (() => void) | null = null;
  const listeners = new Set<() => void>();
  const publish = (value: ContactPresenceQueryState) => {
    if (value.snapshot === state.snapshot && value.stale === state.stale) return;
    state = value;
    for (const listener of listeners) listener();
  };
  async function refresh() {
    if (!started || !active || pending !== null || deps.identity() !== key) return;
    const ticket = { epoch }; pending = ticket;
    try {
      const snapshot = await deps.read(binding);
      if (started && active && pending === ticket && epoch === ticket.epoch && deps.identity() === key) {
        goodAtMs = now();
        const shown = state.snapshot;
        publish({ snapshot: shown !== null && samePeople(shown, snapshot) ? shown : snapshot, stale: false });
      }
    } catch {
      if (pending === ticket && epoch === ticket.epoch && state.snapshot !== null &&
          now() - goodAtMs >= PRESENCE_STALE_AFTER_MS) {
        publish({ snapshot: state.snapshot, stale: true });
      }
    } finally { if (pending === ticket) pending = null; }
  }
  function identityChanged() {
    const valid = deps.identity() === key;
    if (valid === active) return;
    active = valid; epoch += 1; pending = null;
    publish(empty);
    if (valid) void refresh();
  }
  return { getSnapshot: () => state,
    subscribe(listener: () => void) { listeners.add(listener); return () => { listeners.delete(listener); }; }, refresh,
    start() { if (started) return; started = true; unsubscribe = deps.subscribeIdentity(identityChanged); identityChanged(); },
    stop() { started = false; active = false; epoch += 1; pending = null; unsubscribe?.(); unsubscribe = null; publish(empty); },
  };
}
