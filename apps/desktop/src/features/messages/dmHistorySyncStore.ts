// The DM history sync status the conversations on screen show (`dmHistorySync.ts`). One
// `dm-history-sync-changed` listener serves every view; it stands while any view watches and goes
// with the last one, which drops the status. The listener stands before the status is read, so
// no change falls between the two: an event that lands while a read is out wins over the read,
// which is dropped (an event carries the whole status). A failed read leaves the status unknown
// until the next event, which shows nothing.

import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import type { UnlistenFn } from "@tauri-apps/api/event";

import {
  getDmHistorySyncStatus,
  listenForDmHistorySyncStatus,
  type DmHistorySyncStatus,
} from "../../bridge/dmHistorySyncBridge";

import {
  DM_HISTORY_SYNC_SHOW_DELAY_MS,
  dmHistorySyncView,
  type DmHistorySyncView,
} from "./dmHistorySync";

let status: DmHistorySyncStatus | null = null;
/** Bumped by every event, so a read an event overtook is dropped. */
let generation = 0;
let views = 0;
let listening: Promise<UnlistenFn> | null = null;
const subscribers = new Set<() => void>();

function notify(): void {
  for (const subscriber of subscribers) subscriber();
}

function set(next: DmHistorySyncStatus | null): void {
  status = next;
  notify();
}

function onStatus(next: DmHistorySyncStatus): void {
  generation += 1;
  set(next);
}

function read(): void {
  const asked = generation;
  void getDmHistorySyncStatus().then(
    (answer) => {
      if (generation === asked) set(answer);
    },
    () => undefined,
  );
}

/** Starts watching; the returned function stops it. */
export function watchDmHistorySync(): () => void {
  views += 1;
  if (listening === null) {
    const started = listenForDmHistorySyncStatus(onStatus);
    listening = started;
    // Without the event channel (a test) the status is still read once; the next watch asks the
    // channel to listen again.
    void started.then(read, () => {
      if (listening === started) listening = null;
      read();
    });
  }
  let stopped = false;
  return () => {
    if (stopped) return;
    stopped = true;
    views -= 1;
    if (views > 0) return;
    const stopping = listening;
    listening = null;
    generation += 1;
    set(null);
    if (stopping !== null) void stopping.then((stop) => stop(), () => undefined);
  };
}

function subscribe(subscriber: () => void): () => void {
  subscribers.add(subscriber);
  return () => subscribers.delete(subscriber);
}

/**
 * The history being pulled for `accountId` while the calling view is mounted, once the sync has
 * held for `DM_HISTORY_SYNC_SHOW_DELAY_MS`; `null` while none is, and before the first answer.
 */
export function useDmHistorySync(accountId: string): DmHistorySyncView | null {
  useEffect(() => watchDmHistorySync(), []);
  const held = useSyncExternalStore(
    subscribe,
    () => status,
    () => null,
  );
  const view = useMemo(() => dmHistorySyncView(held, accountId), [held, accountId]);
  const syncing = view !== null;
  const [shown, setShown] = useState(false);
  useEffect(() => {
    if (!syncing) {
      setShown(false);
      return undefined;
    }
    const timer = window.setTimeout(() => setShown(true), DM_HISTORY_SYNC_SHOW_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, [syncing]);
  return shown ? view : null;
}
