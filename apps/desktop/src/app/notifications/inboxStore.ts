import { createStore } from "zustand/vanilla";
import { readDeviceInbox, writeDeviceInbox } from "./deviceInboxDatabase";
import { ingestInbox, parseInboxItem, reconcileInbox, trimInbox, type InboxEvent, type InboxFacts, type InboxItem, type InboxOutcome } from "./inboxModel";
export interface InboxDocument { version: 1; items: InboxItem[]; buddyNudgeSeen: boolean; firstFriendSeen: boolean; ext: Record<string, unknown> }
const empty = (): InboxDocument => ({ version: 1, items: [], buddyNudgeSeen: false, firstFriendSeen: false, ext: {} });
export const inboxStore = createStore<{ accountId: string | null; document: InboxDocument; ready: boolean; saveFailed: boolean; open: boolean; nudge: boolean }>(() => ({ accountId: null, document: empty(), ready: false, saveFailed: false, open: false, nudge: false }));
let generation = 0;
let writing = Promise.resolve();
let ready: Promise<void> = Promise.resolve();
let writeTimer: ReturnType<typeof setTimeout> | null = null;
const pendingWrites = new Map<string, { document: InboxDocument; generation: number }>();
export function flushInboxWrites(): Promise<void> {
  if (writeTimer) clearTimeout(writeTimer);
  writeTimer = null;
  for (const [accountId, pending] of pendingWrites) {
    writing = writing.catch(() => {}).then(() => writeDeviceInbox(accountId, pending.document)).then(() => {
      if (pending.generation === generation) inboxStore.setState({ saveFailed: false });
    }, () => { if (pending.generation === generation) inboxStore.setState({ saveFailed: true }); });
  }
  pendingWrites.clear(); return writing;
}
export function persistInbox() {
  const state = inboxStore.getState(); if (!state.accountId || !state.ready) return;
  pendingWrites.set(state.accountId, { document: state.document, generation });
  if (!writeTimer) writeTimer = setTimeout(() => void flushInboxWrites(), 100);
}
const persist = persistInbox;
export function activateInbox(accountId: string | null): Promise<void> {
  void flushInboxWrites();
  const own = ++generation;
  inboxStore.setState({ accountId, document: empty(), ready: false, open: false, nudge: false, saveFailed: false });
  ready = accountId === null ? Promise.resolve() : writing.catch(() => {}).then(() => readDeviceInbox(accountId)).then(raw => {
    if (own !== generation) return;
    const value = raw as Partial<InboxDocument> | undefined;
    const document = value?.version === 1 && Array.isArray(value.items) ? { ...empty(),
      items: trimInbox(value.items.slice(0, 1000).map(parseInboxItem).filter((item): item is InboxItem => item !== null), Date.now()),
      buddyNudgeSeen: value.buddyNudgeSeen === true, firstFriendSeen: value.firstFriendSeen === true,
      ext: value.ext && typeof value.ext === "object" && !Array.isArray(value.ext) ? value.ext : {} } : empty();
    inboxStore.setState({ document, ready: true, nudge: document.firstFriendSeen && !document.buddyNudgeSeen });
  }, () => { if (own === generation) inboxStore.setState({ ready: true, saveFailed: true }); });
  return ready;
}
export async function addInboxEvent(accountId: string, event: InboxEvent): Promise<boolean> {
  const own = generation; await ready;
  const state = inboxStore.getState();
  if (own !== generation || state.accountId !== accountId) return false;
  if (state.document.items.some(item => item.id === event.id || item.receipts.includes(event.id))) return false;
  const items = ingestInbox(state.document.items, event, Date.now());
  const fresh = !state.document.items.some(item => item.id === event.id || item.receipts.includes(event.id));
  inboxStore.setState({ document: { ...state.document, items } }); persist(); return fresh;
}
export function resolveInbox(facts: InboxFacts) {
  const state = inboxStore.getState();
  const items = reconcileInbox(state.document.items, facts);
  if (!items.some((item, i) => item !== state.document.items[i])) return;
  inboxStore.setState({ document: { ...state.document, items } }); persist();
}
export function acknowledgeInbox(id?: string) {
  const { document } = inboxStore.getState();
  inboxStore.setState({ document: { ...document, items: document.items.map(item => !item.acknowledgedAt && (id === undefined || item.id === id) ? { ...item, acknowledgedAt: Date.now() } : item) } }); persist();
}
/** Only call after the source command confirms its outcome. */
export function recordInboxOutcome(id: string, outcome: InboxOutcome) {
  const { document } = inboxStore.getState();
  inboxStore.setState({ document: { ...document, items: document.items.map(item => item.id === id ? { ...item, outcome } : item) } }); persist();
}
export function setBuddyNudge(seen: boolean, firstFriendSeen = true) {
  const { document } = inboxStore.getState();
  inboxStore.setState({ document: { ...document, buddyNudgeSeen: seen, firstFriendSeen }, nudge: !seen }); persist();
}
export function rememberInboxObservation(key: string, value: unknown) {
  const { document } = inboxStore.getState();
  if (JSON.stringify(document.ext[key]) === JSON.stringify(value)) return;
  inboxStore.setState({ document: { ...document, ext: { ...document.ext, [key]: value } } }); persist();
}
/** Receipt of the existing backend read-marker command, shared by all channel views. */
export function recordInboxChannelRead(accountId: string, space: string, channel: string, createdAt: number) {
  const state = inboxStore.getState(); if (state.accountId !== accountId) return;
  if (!state.ready) {
    const own = generation;
    void ready.then(() => { if (own === generation) recordInboxChannelRead(accountId, space, channel, createdAt); });
    return;
  }
  const held = state.document.ext.channelReadMarks;
  const marks = typeof held === "object" && held !== null && !Array.isArray(held) ? held as Record<string, number> : {};
  const key = `${space}/${channel}`;
  const next = { ...marks, [key]: Math.max(typeof marks[key] === "number" ? marks[key] : 0, createdAt) };
  rememberInboxObservation("channelReadMarks", Object.fromEntries(Object.entries(next).sort((a, b) => b[1] - a[1]).slice(0, 500)));
  resolveInbox({ channelRead: next });
}
