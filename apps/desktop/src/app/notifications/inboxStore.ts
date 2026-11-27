import { createStore } from "zustand/vanilla";
import { clearDeviceInbox, readDeviceInbox, writeDeviceInbox } from "./deviceInboxDatabase";
import {
  ingestInbox,
  INBOX_LIMIT,
  metadataInboxEvent,
  parseInboxItem,
  reconcileInbox,
  trimInbox,
  type InboxEvent,
  type InboxFacts,
  type InboxItem,
  type InboxOutcome,
  channelMessageCursor,
} from "./inboxModel";
export interface InboxDocument {
  version: 1;
  items: InboxItem[];
  buddyNudgeSeen: boolean;
  firstFriendSeen: boolean;
  ext: Record<string, unknown>;
}
export const INBOX_READ_TIMEOUT_MS = 5_000;
function boundedRead<T>(operation: Promise<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    const timeout = setTimeout(
      () => reject(new Error("inbox_read_timeout")),
      INBOX_READ_TIMEOUT_MS,
    );
    operation.then(resolve, reject).finally(() => clearTimeout(timeout));
  });
}
const empty = (): InboxDocument => ({
  version: 1,
  items: [],
  buddyNudgeSeen: false,
  firstFriendSeen: false,
  ext: {},
});
export const inboxStore = createStore<{
  accountId: string | null;
  document: InboxDocument;
  ready: boolean;
  readFailed: boolean;
  saveFailed: boolean;
  open: boolean;
  opener: HTMLElement | null;
  nudge: boolean;
}>(() => ({
  accountId: null,
  document: empty(),
  ready: false,
  readFailed: false,
  saveFailed: false,
  open: false,
  opener: null,
  nudge: false,
}));
let generation = 0;
export const inboxSession = () => generation;
let writing = Promise.resolve();
let ready: Promise<void> = Promise.resolve();
let writeTimer: ReturnType<typeof setTimeout> | null = null;
const pendingWrites = new Map<string, { document: InboxDocument; generation: number }>();
export function flushInboxWrites(): Promise<void> {
  if (writeTimer) clearTimeout(writeTimer);
  writeTimer = null;
  for (const [accountId, pending] of pendingWrites) {
    writing = writing
      .catch(() => {})
      .then(() => writeDeviceInbox(accountId, pending.document))
      .then(
        () => {
          if (pending.generation === generation) inboxStore.setState({ saveFailed: false });
        },
        () => {
          if (pending.generation === generation) inboxStore.setState({ saveFailed: true });
        },
      );
  }
  pendingWrites.clear();
  return writing;
}
export function persistInbox() {
  const state = inboxStore.getState();
  if (!state.accountId || !state.ready || state.readFailed) return;
  pendingWrites.set(state.accountId, { document: state.document, generation });
  if (!writeTimer) writeTimer = setTimeout(() => void flushInboxWrites(), 100);
}
const persist = persistInbox;
export function activateInbox(accountId: string | null): Promise<void> {
  void flushInboxWrites();
  const own = ++generation;
  inboxStore.setState({
    accountId,
    document: empty(),
    ready: false,
    readFailed: false,
    open: false,
    opener: null,
    nudge: false,
    saveFailed: false,
  });
  ready =
    accountId === null
      ? Promise.resolve()
      : boundedRead(writing.catch(() => {}).then(() => readDeviceInbox(accountId))).then(
          (raw) => {
            if (own !== generation) return;
            const value = raw as Partial<InboxDocument> | undefined;
            const document =
              value?.version === 1 && Array.isArray(value.items)
                ? {
                    ...empty(),
                    items: trimInbox(
                      value.items
                        .slice(0, 1000)
                        .map(parseInboxItem)
                        .filter((item): item is InboxItem => item !== null),
                      Date.now(),
                    ),
                    buddyNudgeSeen: value.buddyNudgeSeen === true,
                    firstFriendSeen: value.firstFriendSeen === true,
                    ext:
                      value.ext && typeof value.ext === "object" && !Array.isArray(value.ext)
                        ? value.ext
                        : {},
                  }
                : empty();
            inboxStore.setState({
              document,
              ready: true,
              nudge: document.firstFriendSeen && !document.buddyNudgeSeen,
            });
            if (raw !== undefined) persistInbox();
          },
          () => {
            if (own === generation)
              inboxStore.setState({ ready: true, readFailed: true, saveFailed: true });
          },
        );
  return ready;
}
export async function addInboxEvent(accountId: string, event: InboxEvent): Promise<boolean> {
  const own = generation;
  await ready;
  const state = inboxStore.getState();
  if (own !== generation || state.accountId !== accountId || state.readFailed) return false;
  if (removedReceipts(state.document).includes(event.id)) return false;
  if (state.document.items.some((item) => item.id === event.id || item.receipts.includes(event.id)))
    return false;
  const items = ingestInbox(state.document.items, event, Date.now());
  inboxStore.setState({ document: { ...state.document, items } });
  persist();
  return true;
}
export function resolveInbox(facts: InboxFacts) {
  const state = inboxStore.getState();
  const items = reconcileInbox(state.document.items, facts);
  if (!items.some((item, i) => item !== state.document.items[i])) return;
  inboxStore.setState({ document: { ...state.document, items } });
  persist();
}
export function acknowledgeInbox(id?: string) {
  const { document } = inboxStore.getState();
  inboxStore.setState({
    document: {
      ...document,
      items: document.items.map((item) =>
        !item.acknowledgedAt && (id === undefined || item.id === id)
          ? { ...item, acknowledgedAt: Date.now(), manuallyUnread: undefined }
          : item,
      ),
    },
  });
  persist();
}
/** Marking attention never reverses an accepted/declined source action. */
export function markInboxUnread(id: string) {
  const { document } = inboxStore.getState();
  inboxStore.setState({
    document: {
      ...document,
      items: document.items.map((item) => item.id === id
        ? { ...item, acknowledgedAt: null, manuallyUnread: true } : item),
    },
  });
  persist();
}
function removedReceipts(document: InboxDocument): string[] {
  const saved = document.ext.removedReceipts;
  if (!Array.isArray(saved)) return [];
  return saved
    .filter((id): id is string => typeof id === "string" && id.length <= 1000)
    .slice(-INBOX_LIMIT);
}
/** Keep bounded receipts so source recovery cannot resurrect a removed row. */
export function removeInboxItem(id: string) {
  const { document } = inboxStore.getState();
  const item = document.items.find((item) => item.id === id);
  if (!item) return;
  const removed = [...new Set([
    ...removedReceipts(document), ...item.receipts, item.id,
  ])].slice(-INBOX_LIMIT);
  inboxStore.setState({
    document: {
      ...document,
      items: document.items.filter((item) => item.id !== id),
      ext: { ...document.ext, removedReceipts: removed },
    },
  });
  persist();
}
/** Only call after the source command confirms its outcome. */
export function recordInboxOutcome(id: string, outcome: InboxOutcome) {
  const { document } = inboxStore.getState();
  inboxStore.setState({
    document: {
      ...document,
      items: document.items.map((item) => item.id === id
        ? { ...item, outcome, manuallyUnread: undefined } : item),
    },
  });
  persist();
}
export function setBuddyNudge(seen: boolean, firstFriendSeen = true) {
  const { document } = inboxStore.getState();
  inboxStore.setState({
    document: { ...document, buddyNudgeSeen: seen, firstFriendSeen },
    nudge: !seen,
  });
  persist();
}
export function rememberInboxObservation(key: string, value: unknown) {
  const { document } = inboxStore.getState();
  if (JSON.stringify(document.ext[key]) === JSON.stringify(value)) return;
  inboxStore.setState({ document: { ...document, ext: { ...document.ext, [key]: value } } });
  persist();
}
/** A fast path after a proven backend command; background reconciliation reads native authority. */
export function recordInboxChannelRead(
  accountId: string,
  space: string,
  channel: string,
  createdAt: number,
  message: string,
) {
  const state = inboxStore.getState();
  if (state.accountId !== accountId || !state.ready || state.readFailed) return;
  resolveInbox({
    channelCursors: { [`${space}/${channel}`]: channelMessageCursor({ createdAt, message }) },
  });
}
/**
 * A thread's read position moved to `readAtMs` (its newest read message's signed time): the
 * mentions in it up to there are read. A fast path after the thread is marked read, and what a
 * restart learns from the backend's summary.
 */
export function recordInboxThreadRead(
  accountId: string,
  space: string,
  thread: string,
  readAtMs: number | null,
) {
  const state = inboxStore.getState();
  if (state.accountId !== accountId || !state.ready || state.readFailed) return;
  resolveInbox({ threadReads: { [`${space}/${thread}`]: readAtMs } });
}
/** End an account/device lifetime before deleting; stale producers can no longer write it back. */
export function discardInbox(accountId?: string): Promise<void> {
  const state = inboxStore.getState();
  if (!accountId || state.accountId === accountId) {
    generation += 1;
    inboxStore.setState({
      accountId: null,
      document: empty(),
      open: false,
      opener: null,
      nudge: false,
      ready: false,
      readFailed: true,
    });
  }
  if (accountId) pendingWrites.delete(accountId);
  else pendingWrites.clear();
  writing = writing.catch(() => {}).then(() => clearDeviceInbox(accountId));
  return writing;
}

/** Late preview metadata cannot delay delivery, cross an account lifetime or persist a ticket. */
export async function enrichInboxInvite(
  accountId: string,
  id: string,
  patch: { linkHash?: string; space?: string },
): Promise<void> {
  const own = generation;
  await ready;
  const state = inboxStore.getState();
  if (own !== generation || state.accountId !== accountId || state.readFailed) return;
  const items = state.document.items.map((item) =>
    item.id === id && item.source.type === "invite"
      ? { ...item, source: { ...item.source, ...patch } }
      : item,
  );
  if (!items.some((item, i) => item !== state.document.items[i])) return;
  inboxStore.setState({ document: { ...state.document, items } });
  persistInbox();
}

/** Promote quiet history once without duplicating its receipt or resetting resolution state. */
export function upgradeInboxBackfill(id: string, incoming: InboxEvent): void {
  const state = inboxStore.getState();
  const event = metadataInboxEvent(incoming);
  const items = state.document.items.map((item) => {
    if (item.id !== id || item.outcome || item.acknowledgedAt !== null) return item;
    let source = event.source;
    if (
      source.type === "channel" &&
      item.source.type === "channel" &&
      channelMessageCursor(item.source) > channelMessageCursor(source)
    )
      source = item.source;
    return { ...item, actor: event.actor, context: event.context, source, at: Date.now() };
  });
  inboxStore.setState({ document: { ...state.document, items } });
  persistInbox();
}
