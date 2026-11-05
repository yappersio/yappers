import { useEffect, useMemo, useSyncExternalStore } from "react";
import { getContactPresence, type ContactPresenceSnapshot } from "../../bridge/contactPresenceBridge";
import { listenForInvalidations, type AppInvalidatedEvent } from "../../bridge/stateEvents";
import type { ContactSnapshot } from "../../bridge/backend";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { currentSessions, useCurrentSession, type CurrentSession, type SessionIdentity } from "../../state/session/currentSession";
import { useI18n } from "../../i18n/I18nProvider";
import { createContactPresenceQuery, presenceBindingKey, type ContactPresenceQueryState } from "./contactPresenceQuery";
import { personPresenceLabel, type PersonPresence } from "./personPresence";
// Immutable source arrays share one index across every visible person's hook.
const contactIndexes = new WeakMap<readonly ContactSnapshot[], ReadonlyMap<string, ContactSnapshot>>();
const presenceIndexes = new WeakMap<ContactPresenceSnapshot["people"], ReadonlyMap<string, PersonPresence>>();
export function contactIndex(contacts: readonly ContactSnapshot[]): ReadonlyMap<string, ContactSnapshot> {
  let index = contactIndexes.get(contacts);
  if (!index) { index = new Map(contacts.map(contact => [contact.accountId, contact])); contactIndexes.set(contacts, index); }
  return index;
}
export function contactPresenceIndex(people: ContactPresenceSnapshot["people"]): ReadonlyMap<string, PersonPresence> {
  let index = presenceIndexes.get(people);
  if (!index) { index = new Map(people.map(person => [person.accountId, person])); presenceIndexes.set(people, index); }
  return index;
}
const NO_PRESENCE: ReadonlyMap<string, PersonPresence> = new Map();
/** The invalidations after which presence may read differently. */
const presenceScopes: ReadonlySet<AppInvalidatedEvent["scopes"][number]["kind"]> =
  new Set(["spacePresence", "conversation", "delivery", "dmHistory", "activity"]);
const empty: ContactPresenceQueryState = { snapshot: null, stale: false };
const entries = new Map<string, ReturnType<typeof entryFor>>();
function networkReady() {
  const load = canonicalStore.getState().loadState;
  return load.kind === "ready" && load.snapshot.backend.network.state === "ready";
}
function entryFor(session: CurrentSession) {
  // One leading read and one requested trailing read; a timer exists only for
  // pending work, never as an idle polling loop. Reader identity remains query-owned.
  let users = 0, trailing = false, lastStarted = -Infinity;
  let timer: ReturnType<typeof setTimeout> | null = null;
  // #3: an online shown only from a friend's direct answer ends with no event; one read is due then.
  let due: ReturnType<typeof setTimeout> | null = null;
  let inFlight: Promise<ContactPresenceSnapshot> | null = null;
  let queued: { binding: SessionIdentity; resolve(value: ContactPresenceSnapshot): void; reject(error: unknown): void } | null = null;
  const now = () => performance.now();
  const clearTimer = () => { if (timer !== null) clearTimeout(timer); timer = null; };
  const clearDue = () => { if (due !== null) clearTimeout(due); due = null; };
  const readAgainAt = (snapshot: ContactPresenceSnapshot) => {
    clearDue();
    if (users > 0 && snapshot.refreshAtMs !== null) due = setTimeout(() => { due = null; visible(); }, snapshot.refreshAtMs - snapshot.capturedAtMs);
  };
  const wake = () => {
    if (users === 0) return;
    if (queued !== null) pump();
    else if (trailing) requestRefresh();
  };
  function pump() {
    if (inFlight !== null || queued === null || timer !== null) return;
    if (users === 0 || !session.current() || !networkReady()) {
      const abandoned = queued; queued = null; abandoned.reject(new Error("Presence reader ended"));
      return;
    }
    const wait = Math.max(0, 1_000 - (now() - lastStarted));
    if (wait > 0) { timer = setTimeout(() => { timer = null; wake(); }, wait); return; }
    const reading = queued; queued = null;
    trailing = false; lastStarted = now();
    const flight = getContactPresence(reading.binding); inFlight = flight;
    void flight.then(readAgainAt, () => undefined);
    void flight.then(reading.resolve, reading.reject).finally(() => {
      if (inFlight === flight) inFlight = null;
      // The query consumes the settled ticket before a requested trailing refresh.
      queueMicrotask(wake);
    });
  }
  function read(binding: SessionIdentity): Promise<ContactPresenceSnapshot> {
    return new Promise((resolve, reject) => {
      queued?.reject(new Error("Presence reading superseded"));
      queued = { binding, resolve, reject }; pump();
    });
  }
  function requestRefresh() {
    if (users === 0 || !trailing || document.visibilityState === "hidden" || inFlight !== null || queued !== null || timer !== null) return;
    const wait = Math.max(0, 1_000 - (now() - lastStarted));
    if (wait > 0) { timer = setTimeout(() => { timer = null; wake(); }, wait); return; }
    trailing = false; void query.refresh();
  }
  const query = createContactPresenceQuery(session, { read,
    identity: () => session.current() && networkReady() ? presenceBindingKey(session) : null,
    subscribeIdentity(listener) {
      const account = canonicalStore.subscribe(listener), identity = currentSessions.subscribe(listener);
      return () => { account(); identity(); };
    },
  });
  // P-PRESENCE-SCALE: read again on each presence change the backend publishes (a `spacePresence`
  // invalidation of any Space, a full one), on direct-message traffic (a friend's direct answer
  // shows it online, #3), at the time a reading names and when the window shows again; nothing polls.
  let unlisten: Promise<() => void> | null = null;
  const visible = () => { if (document.visibilityState !== "hidden") { trailing = true; requestRefresh(); } };
  const changed = (event: AppInvalidatedEvent) => {
    if (event.accountId !== session.accountId) return;
    if (event.full || event.scopes.some((scope) => presenceScopes.has(scope.kind))) visible();
  };
  return { query, unused: () => users === 0, hold() {
    if (++users === 1) {
      query.start(); document.addEventListener("visibilitychange", visible);
      unlisten = listenForInvalidations(changed);
      // Without the event channel (a test, a preview) presence is read as the lane starts.
      void unlisten.catch(() => undefined);
    }
    return () => { if (--users === 0) {
      document.removeEventListener("visibilitychange", visible); clearTimer(); clearDue(); trailing = false;
      const abandoned = queued; queued = null; abandoned?.reject(new Error("Presence reader ended")); query.stop();
      void unlisten?.then((stop) => stop(), () => undefined); unlisten = null;
    } };
  } };
}
export function usePersonPresenceLookup(readerAccountId?: string | null) {
  const session = useCurrentSession(), { messages, localeTag } = useI18n();
  const valid = session !== null && (readerAccountId === undefined || readerAccountId === session.accountId);
  const key = valid && session !== null ? `${presenceBindingKey(session)}:${session.epoch}` : null;
  const entry = useMemo(() => {
    if (key === null || session === null) return null;
    let found = entries.get(key);
    if (found === undefined) {
      for (const [oldKey, old] of entries) if (old.unused()) entries.delete(oldKey);
      found = entryFor(session); entries.set(key, found);
    }
    return found;
  }, [key]);
  useEffect(() => entry?.hold(), [entry]);
  const state = useSyncExternalStore(entry?.query.subscribe ?? (() => () => undefined),
    entry?.query.getSnapshot ?? (() => empty), entry?.query.getSnapshot ?? (() => empty));
  const people = valid && session?.current() && state.snapshot !== null && !state.stale
    ? contactPresenceIndex(state.snapshot.people) : NO_PRESENCE;
  return useMemo(() => Object.assign((peer: string, requestedStatus?: string | null) => {
    // The lane owns staleness: its last good reading shows until reads have failed for a while.
    const now = Date.now(), snapshot = state.snapshot;
    const usable = valid && session !== null && session.current() && snapshot !== null && !state.stale;
    const presence: PersonPresence | null = usable ? people.get(peer) ?? null : null;
    const load = canonicalStore.getState().loadState;
    const contact = valid && session !== null && load.kind === "ready" && load.snapshot.account.state === "ready" && load.snapshot.account.accountId === session.accountId
      ? contactIndex(load.snapshot.account.contacts).get(peer) : null;
    const chosenStatus = requestedStatus === undefined ? contact?.state === "accepted" ? contact.profile?.status ?? null : null : requestedStatus;
    return { ...personPresenceLabel(presence, chosenStatus, now, localeTag, messages.spaceAdmin), presence, chosenStatus };
  }, { people }), [state, key, session, valid, localeTag, messages.spaceAdmin, people]);
}
