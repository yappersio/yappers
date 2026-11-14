import { useCallback, useEffect, useMemo, useRef } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";
import { commandErrorCode, type ContactSnapshot, type ConversationPageResponse } from "../../bridge/backend";
import { getDmSummaryPages } from "../../bridge/dmSummaryBridge";
import { listenForInvalidations } from "../../bridge/stateEvents";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { conversationKey, conversationStore } from "./conversationStore";
import { chatLockStore } from "../chatLock/chatLockStore";
import { acceptDmSummary, type DmSummary } from "./dmSummaryModel";
import { CatchUpQueue } from "./catchUpQueue";
import { SummaryCatchUp, SummaryFreshness, recentSummaryPeers } from "./dmSummaryRefresh";

interface Cache { accountId: string | null; entries: Readonly<Record<string, DmSummary>>; }
export const dmSummaryStore = createStore<Cache>(() => ({ accountId: null, entries: {} }));
const EMPTY: Readonly<Record<string, DmSummary>> = Object.freeze({});
const running = new Map<string, Promise<void>>();
const protectedUntil = new Map<string, number>();
const visiblePeers = new Map<string, number>();
/** Counts every notice that could change a summary, also while no screen shows the dmSummaryStore. */
const freshness = new SummaryFreshness();
/**
 * The rows read at once. They go to the backend together, in one `get_dm_summary_pages` call that
 * answers each with only what a row shows, so a list of friends costs a few calls, not one page of
 * fifty DMs per friend.
 */
const SUMMARY_READS = 16;
type SummaryWaiter = { resolve(page: ConversationPageResponse): void; reject(error: unknown): void };
const summaryBatch = new Map<string, SummaryWaiter[]>();
function summaryPage(peerAccountId: string): Promise<ConversationPageResponse> {
  return new Promise((resolve, reject) => {
    const waiting = summaryBatch.get(peerAccountId);
    if (waiting) waiting.push({ resolve, reject });
    else summaryBatch.set(peerAccountId, [{ resolve, reject }]);
    // Every read the queue starts in this turn joins the same call.
    if (summaryBatch.size === 1 && !waiting) queueMicrotask(flushSummaryPages);
  });
}
function flushSummaryPages() {
  const taken = new Map(summaryBatch);
  summaryBatch.clear();
  if (taken.size === 0) return;
  getDmSummaryPages([...taken.keys()]).then(rows => {
    for (const row of rows) {
      for (const waiter of taken.get(row.peerAccountId) ?? []) {
        if (row.page !== null) waiter.resolve(row.page); else waiter.reject({ code: row.errorCode });
      }
      taken.delete(row.peerAccountId);
    }
    for (const waiters of taken.values()) for (const waiter of waiters) waiter.reject({ code: "message_history_failed" });
  }, error => { for (const waiters of taken.values()) for (const waiter of waiters) waiter.reject(error); });
}
/** Visible rows (`ensure`) go first, then the newest conversations, which the list shows on top. */
const reads = new CatchUpQueue(
  peerAccountId => {
    const accountId = dmSummaryStore.getState().accountId;
    const token = catchUp.readToken();
    return (accountId === null ? Promise.resolve() : load(accountId, peerAccountId)).finally(() => catchUp.finished(peerAccountId, token));
  },
  peerAccountId => visiblePeers.has(peerAccountId) || (protectedUntil.get(peerAccountId) ?? 0) > Date.now() ? Number.MAX_SAFE_INTEGER
    : dmSummaryStore.getState().entries[peerAccountId]?.updatedAt ?? 0,
  SUMMARY_READS, 8,
);
const catchUp = new SummaryCatchUp(
  freshness, reads,
  () => Object.keys(dmSummaryStore.getState().entries),
  () => Object.keys(dmSummaryStore.getState().entries).filter(peerAccountId => visiblePeers.has(peerAccountId) || (protectedUntil.get(peerAccountId) ?? 0) > Date.now()),
  () => recentSummaryPeers(dmSummaryStore.getState().entries),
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
  if (!acceptedPeer(accountId, peerAccountId) || dmSummaryStore.getState().accountId !== accountId) return;
  dmSummaryStore.setState({ entries: acceptDmSummary(dmSummaryStore.getState().entries, peerAccountId, page) });
}
/** A summary is read again when it is not ready, or a change notice came after its read began. */
function needsRead(peerAccountId: string) {
  return dmSummaryStore.getState().entries[peerAccountId]?.status !== "ready" || !freshness.isCurrent(peerAccountId);
}
function load(accountId: string, peerAccountId: string): Promise<void> {
  if (!acceptedPeer(accountId, peerAccountId) || dmSummaryStore.getState().accountId !== accountId) return Promise.resolve();
  const key = conversationKey(accountId, peerAccountId);
  if (running.has(key)) return running.get(key)!;
  const held = dmSummaryStore.getState().entries[peerAccountId];
  if (!needsRead(peerAccountId)) return Promise.resolve();
  const captured = epoch, startedAt = freshness.begin();
  let again = false;
  dmSummaryStore.setState({ entries: { ...dmSummaryStore.getState().entries, [peerAccountId]: held ? { ...held, status: "loading" } : {
    peerAccountId, locked: false, preview: null, updatedAt: null, unread: 0, unreadPartial: true, hasHistory: false,
    status: "loading", errorCode: null, revision: -1,
  } } });
  const request = summaryPage(peerAccountId).then(page => {
    if (captured !== epoch) return;
    chatLockStore.getState().noteLocked(`dm:${peerAccountId}`, page.locked === true);
    accept(accountId, peerAccountId, page);
    if (!dmSummaryStore.getState().entries[peerAccountId]) return;
    freshness.finish(peerAccountId, startedAt);
    // A notice came while this read ran: one more read, however many came.
    again = !freshness.isCurrent(peerAccountId);
  }, error => {
    if (captured !== epoch || !current(accountId) || dmSummaryStore.getState().accountId !== accountId) return;
    const before = dmSummaryStore.getState().entries[peerAccountId];
    if (before) dmSummaryStore.setState({ entries: { ...dmSummaryStore.getState().entries, [peerAccountId]: { ...before, status: "error", errorCode: commandErrorCode(error) } } });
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
    const entries = dmSummaryStore.getState().entries;
    for (const scope of event.scopes) {
      if (scope.kind !== "conversation" || !entries[scope.peerAccountId]) continue;
      freshness.mark(scope.peerAccountId); reads.add([scope.peerAccountId]);
    }
  }).then(stop => { if (captured === epoch) unlisten = stop; else stop(); }, () => { if (captured === epoch) listening = false; });
}
function reset(accountId: string | null) {
  ++epoch; consumers = 0; listening = false; unlisten?.(); stopConversations?.(); unlisten = null; stopConversations = null;
  catchUp.cancel(); reads.setOpen(false); freshness.reset(); protectedUntil.clear(); visiblePeers.clear();
  dmSummaryStore.setState({ accountId, entries: {} });
}
function retain(accountId: string): () => void {
  if (!current(accountId)) return () => undefined;
  if (dmSummaryStore.getState().accountId !== accountId) reset(accountId);
  listen(accountId);
  if (++consumers === 1) {
    const copyLoadedTail = () => {
      const state = conversationStore.getState();
      if (state.accountId !== accountId) return;
      for (const [key, entry] of Object.entries(state.entries)) {
        if (entry.window.mode !== "tail" || (entry.status !== "ready" && entry.status !== "refreshing")) continue;
        accept(accountId, key.slice(accountId.length + 1), { revision: entry.revision, messages: [...entry.messages], nextBeforeSeq: entry.nextBeforeSeq,
          readThroughSeq: entry.readThroughSeq, readThroughCreatedAtMs: entry.readThroughCreatedAtMs });
      }
    };
    copyLoadedTail(); stopConversations = conversationStore.subscribe(copyLoadedTail);
    // Notices that came while no screen showed the cache are read now, a few at a time.
    reads.setOpen(true); reads.add(Object.keys(dmSummaryStore.getState().entries).filter(needsRead));
  }
  const captured = epoch;
  return () => { if (captured !== epoch) return; if (--consumers === 0) { stopConversations?.(); stopConversations = null; catchUp.cancel(); reads.setOpen(false); } };
}

/** Shared by Home and the DM list. It reads summaries without moving an open archive window. */
export function useDmSummaries(accountId: string, contacts: readonly ContactSnapshot[], all = false) {
  const peers = useMemo(() => contacts.filter(contact => contact.state === "accepted").map(contact => contact.accountId), [contacts]);
  const allowed = useRef(new Set(peers)); allowed.current = new Set(peers);
  const summaries = useStore(dmSummaryStore, state => state.accountId === accountId ? state.entries : EMPTY);
  useEffect(() => retain(accountId), [accountId]);
  const ensure = useCallback((peerAccountId: string) => {
    if (allowed.current.has(peerAccountId)) { protectedUntil.set(peerAccountId, Date.now() + 30_000); catchUp.foreground([peerAccountId]); void load(accountId, peerAccountId); }
  }, [accountId]);
  const peerKey = peers.join(":");
  useEffect(() => {
    if (dmSummaryStore.getState().accountId !== accountId) return;
    const entries = Object.fromEntries(Object.entries(dmSummaryStore.getState().entries).filter(([peer]) => allowed.current.has(peer)));
    for (const peer of Object.keys(dmSummaryStore.getState().entries)) if (!allowed.current.has(peer)) { protectedUntil.delete(peer); freshness.forget(peer); }
    if (Object.keys(entries).length !== Object.keys(dmSummaryStore.getState().entries).length) dmSummaryStore.setState({ entries });
    reads.add((all ? peers : peers.slice(0, 12)).filter(needsRead));
  }, [accountId, peerKey, all]);
  return { summaries, ensure };
}

/** The Chats viewport owns these priorities until it scrolls, hides or changes account. */
export function useDmSummaryVisibility(accountId: string, peers: readonly string[]): void {
  const key = peers.join(":");
  useEffect(() => {
    if (dmSummaryStore.getState().accountId !== accountId) return;
    const captured = epoch;
    const shown = key.split(":").filter(peer => acceptedPeer(accountId, peer));
    for (const peer of shown) visiblePeers.set(peer, (visiblePeers.get(peer) ?? 0) + 1);
    catchUp.foreground(shown);
    return () => {
      if (captured !== epoch) return;
      for (const peer of shown) {
        const remaining = (visiblePeers.get(peer) ?? 1) - 1;
        if (remaining > 0) visiblePeers.set(peer, remaining); else visiblePeers.delete(peer);
      }
    };
  }, [accountId, key]);
}

/** Ready shell owns freshness even when every tab Activity has paused its effects. */
export function useDmSummaryOwner(accountId: string): void {
  useEffect(() => {
    const release = retain(accountId);
    const prune = () => {
      const load = canonicalStore.getState().loadState;
      if (load.kind !== "ready" || dmSummaryStore.getState().accountId !== accountId) return;
      const account = load.snapshot.account;
      if (account.state === "uninitialized" || (account.state === "ready" && account.accountId !== accountId)) {
        reset(null); return;
      }
      if (account.state !== "ready") return;
      const accepted = new Set(account.contacts.filter(contact => contact.state === "accepted").map(contact => contact.accountId));
      const entries = Object.fromEntries(Object.entries(dmSummaryStore.getState().entries).filter(([peer]) => accepted.has(peer)));
      for (const peer of Object.keys(dmSummaryStore.getState().entries)) if (!accepted.has(peer)) { protectedUntil.delete(peer); freshness.forget(peer); }
      if (Object.keys(entries).length !== Object.keys(dmSummaryStore.getState().entries).length) dmSummaryStore.setState({ entries });
      reads.add([...accepted].filter(needsRead));
    };
    prune(); const unsubscribe = canonicalStore.subscribe(prune);
    return () => { unsubscribe(); prune(); release(); };
  }, [accountId]);
}
