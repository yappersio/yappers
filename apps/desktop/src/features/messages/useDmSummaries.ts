import { useCallback, useEffect, useMemo, useRef } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";
import { commandErrorCode, getConversationPage, type ContactSnapshot, type ConversationPageResponse } from "../../bridge/backend";
import { listenForInvalidations } from "../../bridge/stateEvents";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { conversationKey, conversationStore } from "./conversationStore";
import { dmSummaryOf, type DmSummary } from "./dmSummaryModel";
import { CatchUpQueue } from "./catchUpQueue";
import { SummaryCatchUp, SummaryFreshness } from "./dmSummaryRefresh";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

interface Cache { accountId: string | null; entries: Readonly<Record<string, DmSummary>>; }
const cache = createStore<Cache>(() => ({ accountId: null, entries: {} }));
const EMPTY: Readonly<Record<string, DmSummary>> = Object.freeze({});
const running = new Map<string, Promise<void>>();
const touched = new Map<string, number>();
const protectedUntil = new Map<string, number>();
/** Counts every notice that could change a summary, also while no screen shows the cache. */
const freshness = new SummaryFreshness();
/** Visible rows (`ensure`) go first, then the newest conversations, which the list shows on top. */
const reads = new CatchUpQueue(
  peerAccountId => {
    const accountId = cache.getState().accountId;
    return accountId === null ? Promise.resolve() : load(accountId, peerAccountId);
  },
  peerAccountId => (protectedUntil.get(peerAccountId) ?? 0) > Date.now() ? Number.MAX_SAFE_INTEGER
    : cache.getState().entries[peerAccountId]?.updatedAt ?? 0,
);
const catchUp = new SummaryCatchUp(
  freshness, reads,
  () => Object.keys(cache.getState().entries),
  () => Object.keys(cache.getState().entries).filter(peerAccountId => (protectedUntil.get(peerAccountId) ?? 0) > Date.now()),
);
let epoch = 0, consumers = 0, listening = false, unlisten: (() => void) | null = null, stopConversations: (() => void) | null = null;
function current(accountId: string) {
  const load = canonicalStore.getState().loadState;
  return load.kind === "ready" && load.snapshot.account.state === "ready" && load.snapshot.account.accountId === accountId;
}
function acceptedPeer(accountId: string, peerAccountId: string) {
  const load = canonicalStore.getState().loadState;
  return load.kind === "ready" && load.snapshot.account.state === "ready" && load.snapshot.account.accountId === accountId &&
    load.snapshot.account.contacts.some(contact => contact.accountId === peerAccountId && contact.state === "accepted");
}
function accept(accountId: string, peerAccountId: string, page: ConversationPageResponse) {
  if (!acceptedPeer(accountId, peerAccountId) || cache.getState().accountId !== accountId) return;
  const held = cache.getState().entries[peerAccountId];
  if (held && held.revision > page.revision) return;
  if (held?.revision === page.revision && held.status === "ready") return;
  touched.set(peerAccountId, Date.now());
  const entries = { ...cache.getState().entries, [peerAccountId]: dmSummaryOf(peerAccountId, page) };
  const keys = Object.keys(entries);
  if (keys.length > 512) {
    const candidates = keys.filter(key => key !== peerAccountId).sort((a, b) => (touched.get(a) ?? 0) - (touched.get(b) ?? 0));
    const victim = candidates.find(key => (protectedUntil.get(key) ?? 0) <= Date.now()) ?? candidates[0];
    if (victim) { delete entries[victim]; touched.delete(victim); protectedUntil.delete(victim); freshness.forget(victim); }
  }
  cache.setState({ entries });
}
/** A summary is read again when it is not ready, or a change notice came after its read began. */
function needsRead(peerAccountId: string) {
  return cache.getState().entries[peerAccountId]?.status !== "ready" || !freshness.isCurrent(peerAccountId);
}
function load(accountId: string, peerAccountId: string): Promise<void> {
  if (!acceptedPeer(accountId, peerAccountId) || cache.getState().accountId !== accountId) return Promise.resolve();
  const key = conversationKey(accountId, peerAccountId);
  if (running.has(key)) return running.get(key)!;
  const held = cache.getState().entries[peerAccountId];
  if (!needsRead(peerAccountId)) return Promise.resolve();
  const captured = epoch, startedAt = freshness.begin();
  let again = false;
  cache.setState({ entries: { ...cache.getState().entries, [peerAccountId]: held ? { ...held, status: "loading" } : {
    peerAccountId, preview: null, updatedAt: null, unread: 0, unreadPartial: true, hasHistory: false,
    status: "loading", errorCode: null, revision: -1,
  } } });
  const request = getConversationPage(peerAccountId, null).then(page => {
    if (captured !== epoch) return;
    accept(accountId, peerAccountId, page);
    if (!cache.getState().entries[peerAccountId]) return;
    freshness.finish(peerAccountId, startedAt);
    // A notice came while this read ran: one more read, however many came.
    again = !freshness.isCurrent(peerAccountId);
  }, error => {
    if (captured !== epoch || !current(accountId) || cache.getState().accountId !== accountId) return;
    const before = cache.getState().entries[peerAccountId];
    if (before) cache.setState({ entries: { ...cache.getState().entries, [peerAccountId]: { ...before, status: "error", errorCode: commandErrorCode(error) } } });
  }).finally(() => {
    if (running.get(key) === request) running.delete(key);
    if (again && captured === epoch) reads.add([peerAccountId]);
  });
  running.set(key, request);
  return request;
}
/** A full notice names no conversation: what `SummaryCatchUp` reads again depends on its cause. */
function listen(accountId: string) {
  if (listening) return;
  listening = true;
  const captured = epoch;
  void listenForInvalidations(event => {
    if (captured !== epoch || !current(accountId) || (event.accountId !== null && event.accountId !== accountId)) return;
    if (event.full) { catchUp.full(event.fullCause); return; }
    const entries = cache.getState().entries;
    for (const scope of event.scopes) {
      if (scope.kind !== "conversation" || !entries[scope.peerAccountId]) continue;
      freshness.mark(scope.peerAccountId); reads.add([scope.peerAccountId]);
    }
  }).then(stop => { if (captured === epoch) unlisten = stop; else stop(); }, () => { if (captured === epoch) listening = false; });
}
function reset(accountId: string | null) {
  ++epoch; consumers = 0; listening = false; unlisten?.(); stopConversations?.(); unlisten = null; stopConversations = null;
  catchUp.cancel(); reads.setOpen(false); freshness.reset(); touched.clear(); protectedUntil.clear();
  cache.setState({ accountId, entries: {} });
}
function retain(accountId: string): () => void {
  if (!current(accountId)) return () => undefined;
  if (cache.getState().accountId !== accountId) reset(accountId);
  listen(accountId);
  if (++consumers === 1) {
    const copyLoadedTail = () => {
      const state = conversationStore.getState();
      if (state.accountId !== accountId) return;
      for (const entry of Object.values(state.entries)) {
        if (entry.window.mode !== "tail" || (entry.status !== "ready" && entry.status !== "refreshing") || !entry.messages[0]) continue;
        accept(accountId, entry.messages[0].peerAccountId, { revision: entry.revision, messages: [...entry.messages], nextBeforeSeq: entry.nextBeforeSeq,
          readThroughSeq: entry.readThroughSeq, readThroughCreatedAtMs: entry.readThroughCreatedAtMs });
      }
    };
    copyLoadedTail(); stopConversations = conversationStore.subscribe(copyLoadedTail);
    // Notices that came while no screen showed the cache are read now, a few at a time.
    reads.setOpen(true); reads.add(Object.keys(cache.getState().entries).filter(needsRead));
  }
  const captured = epoch;
  return () => { if (captured !== epoch) return; if (--consumers === 0) { stopConversations?.(); stopConversations = null; reads.setOpen(false); } };
}

/** Shared by Home and the DM list. It reads summaries without moving an open archive window. */
export function useDmSummaries(accountId: string, contacts: readonly ContactSnapshot[], all = false) {
  const peers = useMemo(() => contacts.filter(contact => contact.state === "accepted").map(contact => contact.accountId), [contacts]);
  const allowed = useRef(new Set(peers)); allowed.current = new Set(peers);
  const summaries = useStore(cache, state => state.accountId === accountId ? state.entries : EMPTY);
  useEffect(() => retain(accountId), [accountId]);
  const ensure = useCallback((peerAccountId: string) => {
    if (allowed.current.has(peerAccountId)) { touched.set(peerAccountId, Date.now()); protectedUntil.set(peerAccountId, Date.now() + 30_000); void load(accountId, peerAccountId); }
  }, [accountId]);
  const peerKey = peers.join(":");
  useEffect(() => {
    if (cache.getState().accountId === accountId) reads.add((all ? peers : peers.slice(0, 12)).filter(needsRead));
  }, [accountId, peerKey, all]);
  return { summaries, ensure };
}

/** Ready shell owns freshness even when every tab Activity has paused its effects. */
export function useDmSummaryOwner(accountId: string): void {
  useEffect(() => {
    if (!isMobileRuntime()) return;
    const release = retain(accountId);
    const prune = () => {
      const load = canonicalStore.getState().loadState;
      if (load.kind !== "ready" || cache.getState().accountId !== accountId) return;
      const account = load.snapshot.account;
      if (account.state === "uninitialized" || (account.state === "ready" && account.accountId !== accountId)) {
        reset(null); return;
      }
      if (account.state !== "ready") return;
      const accepted = new Set(account.contacts.filter(contact => contact.state === "accepted").map(contact => contact.accountId));
      const entries = Object.fromEntries(Object.entries(cache.getState().entries).filter(([peer]) => accepted.has(peer)));
      for (const peer of Object.keys(cache.getState().entries)) if (!accepted.has(peer)) { touched.delete(peer); protectedUntil.delete(peer); freshness.forget(peer); }
      if (Object.keys(entries).length !== Object.keys(cache.getState().entries).length) cache.setState({ entries });
    };
    prune(); const unsubscribe = canonicalStore.subscribe(prune);
    return () => { unsubscribe(); prune(); release(); };
  }, [accountId]);
}
