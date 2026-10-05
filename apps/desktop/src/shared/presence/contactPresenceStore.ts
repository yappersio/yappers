import { useEffect, useMemo, useSyncExternalStore } from "react";
import { getContactPresence } from "../../bridge/contactPresenceBridge";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { currentSessions, useCurrentSession, type CurrentSession } from "../../state/session/currentSession";
import { useI18n } from "../../i18n/I18nProvider";
import { createContactPresenceQuery, presenceBindingKey, type ContactPresenceQueryState } from "./contactPresenceQuery";
import { personPresenceLabel, type PersonPresence } from "./personPresence";
const empty: ContactPresenceQueryState = { snapshot: null, stale: false };
const entries = new Map<string, ReturnType<typeof entryFor>>();
function networkReady() {
  const load = canonicalStore.getState().loadState;
  return load.kind === "ready" && load.snapshot.backend.network.state === "ready";
}
function entryFor(session: CurrentSession) {
  const query = createContactPresenceQuery(session, { read: getContactPresence,
    identity: () => session.current() && networkReady() ? presenceBindingKey(session) : null,
    subscribeIdentity(listener) {
      const account = canonicalStore.subscribe(listener), identity = currentSessions.subscribe(listener);
      return () => { account(); identity(); };
    },
  });
  let users = 0, timer: ReturnType<typeof setInterval> | null = null;
  const visible = () => {
    if (timer !== null) clearInterval(timer); timer = null;
    if (document.visibilityState !== "hidden") { void query.refresh(); timer = setInterval(() => void query.refresh(), 5_000); }
  };
  return { query, unused: () => users === 0, hold() {
    if (++users === 1) { query.start(); visible(); document.addEventListener("visibilitychange", visible); }
    return () => { if (--users === 0) {
      if (timer !== null) clearInterval(timer); timer = null;
      document.removeEventListener("visibilitychange", visible); query.stop();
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
  return useMemo(() => (peer: string, requestedStatus?: string | null) => {
    // The lane owns staleness: its last good reading shows until reads have failed for a while.
    const now = Date.now(), snapshot = state.snapshot;
    const usable = valid && session !== null && session.current() && snapshot !== null && !state.stale;
    const presence: PersonPresence | null = usable ? snapshot.people.find(row => row.accountId === peer) ?? null : null;
    const load = canonicalStore.getState().loadState;
    const contact = valid && session !== null && load.kind === "ready" && load.snapshot.account.state === "ready" && load.snapshot.account.accountId === session.accountId
      ? load.snapshot.account.contacts.find(contact => contact.accountId === peer) : null;
    const chosenStatus = requestedStatus === undefined ? contact?.state === "accepted" ? contact.profile?.status ?? null : null : requestedStatus;
    return { ...personPresenceLabel(presence, chosenStatus, now, localeTag, messages.spaceAdmin), presence, chosenStatus };
  }, [state, key, session, valid, localeTag, messages.spaceAdmin]);
}
