import { useCallback, useEffect, useMemo, useRef } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";
import { commandErrorCode, getConversationPage, type ContactSnapshot, type ConversationPageResponse } from "../../bridge/backend";
import { listenForInvalidations } from "../../bridge/stateEvents";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { conversationKey, conversationStore } from "./conversationStore";
import { dmSummaryOf, type DmSummary } from "./dmSummaryModel";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

interface Cache { accountId: string | null; entries: Readonly<Record<string, DmSummary>>; }
const cache = createStore<Cache>(() => ({ accountId: null, entries: {} }));
const EMPTY: Readonly<Record<string, DmSummary>> = Object.freeze({});
const running = new Map<string, Promise<void>>();
const touched = new Map<string, number>();
const protectedUntil = new Map<string, number>();
let epoch = 0, consumers = 0, unlisten: (() => void) | null = null, stopConversations: (() => void) | null = null;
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
    if (victim) { delete entries[victim]; touched.delete(victim); protectedUntil.delete(victim); }
  }
  cache.setState({ entries });
}
function load(accountId: string, peerAccountId: string, refresh = false): Promise<void> {
  if (!acceptedPeer(accountId, peerAccountId) || cache.getState().accountId !== accountId) return Promise.resolve();
  const key = conversationKey(accountId, peerAccountId);
  if (running.has(key)) return running.get(key)!;
  const held = cache.getState().entries[peerAccountId];
  if (!refresh && held?.status === "ready") return Promise.resolve();
  const captured = epoch;
  cache.setState({ entries: { ...cache.getState().entries, [peerAccountId]: held ? { ...held, status: "loading" } : {
    peerAccountId, preview: null, updatedAt: null, unread: 0, unreadPartial: true, hasHistory: false,
    status: "loading", errorCode: null, revision: -1,
  } } });
  const request = getConversationPage(peerAccountId, null).then(page => {
    if (captured === epoch) accept(accountId, peerAccountId, page);
  }, error => {
    if (captured !== epoch || !current(accountId) || cache.getState().accountId !== accountId) return;
    const before = cache.getState().entries[peerAccountId];
    if (before) cache.setState({ entries: { ...cache.getState().entries, [peerAccountId]: { ...before, status: "error", errorCode: commandErrorCode(error) } } });
  }).finally(() => { if (running.get(key) === request) running.delete(key); });
  running.set(key, request);
  return request;
}
function retain(accountId: string): () => void {
  if (!current(accountId)) return () => undefined;
  if (cache.getState().accountId !== accountId) {
    ++epoch; consumers = 0; unlisten?.(); stopConversations?.(); unlisten = null; stopConversations = null;
    cache.setState({ accountId, entries: {} });
    touched.clear(); protectedUntil.clear();
  }
  ++consumers;
  if (consumers === 1) {
    const captured = epoch;
    void listenForInvalidations(event => {
      if (captured !== epoch || !current(accountId) || (event.accountId !== null && event.accountId !== accountId)) return;
      for (const scope of event.scopes) if (scope.kind === "conversation" && cache.getState().entries[scope.peerAccountId]) void load(accountId, scope.peerAccountId, true);
    }).then(stop => { if (captured === epoch && consumers > 0) unlisten = stop; else stop(); }, () => undefined);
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
  }
  const captured = epoch;
  return () => { if (captured !== epoch) return; if (--consumers === 0) { unlisten?.(); stopConversations?.(); unlisten = null; stopConversations = null; } };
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
    let live = true;
    const queue = all ? [...peers] : peers.slice(0, 12);
    const worker = async () => { while (live && queue.length && current(accountId)) await load(accountId, queue.shift()!); };
    void Promise.all([worker(), worker()]);
    return () => { live = false; };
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
        ++epoch; consumers = 0; unlisten?.(); stopConversations?.(); unlisten = null; stopConversations = null;
        cache.setState({ accountId: null, entries: {} }); touched.clear(); protectedUntil.clear(); return;
      }
      if (account.state !== "ready") return;
      const accepted = new Set(account.contacts.filter(contact => contact.state === "accepted").map(contact => contact.accountId));
      const entries = Object.fromEntries(Object.entries(cache.getState().entries).filter(([peer]) => accepted.has(peer)));
      for (const peer of Object.keys(cache.getState().entries)) if (!accepted.has(peer)) { touched.delete(peer); protectedUntil.delete(peer); }
      if (Object.keys(entries).length !== Object.keys(cache.getState().entries).length) cache.setState({ entries });
    };
    prune(); const unsubscribe = canonicalStore.subscribe(prune);
    return () => { unsubscribe(); prune(); release(); };
  }, [accountId]);
}
