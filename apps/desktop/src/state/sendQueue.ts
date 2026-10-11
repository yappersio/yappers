// The message send queue (MC3 finding F2: "nothing the user types is ever
// lost"). A composer hands its text over and clears at once; the queue sends
// each target's messages one at a time, in the order they were written,
// whatever the composer does meanwhile (another message, a channel switch).
// Every message waiting or on its way shows as a pending row in its timeline
// (the owner renders `rows` and `status`); a failed one stays, and blocks the
// ones after it so the order holds, until the reader retries or discards it.
// A sent row stays until the timeline's own page holds the message (`settle`),
// and `aliases` keeps the confirmed message's key on the pending row's local
// id, so the row keeps its place and its identity when it turns confirmed.
//
// Pure of React: a zustand vanilla store per queue, module-level in its
// owners, so it outlives the composer and the timeline that show it.

import { createStore, type StoreApi } from "zustand/vanilla";

export type SendItemState = "queued" | "sending" | "sent" | "failed";

/** One message the reader wrote, as the queue holds it. */
export interface PendingSend<Target> {
  localId: string;
  /** The target's key (a channel, a conversation). */
  key: string;
  target: Target;
  text: string;
  createdAtMs: number;
}

export interface SendStatus {
  state: SendItemState;
  errorCode: string | null;
  /** The sent message's own id (its page key), once the backend confirmed it. */
  confirmationId: string | null;
}

export interface SendQueueState<Target> {
  /** Per target key, in the order written; changes only when a row comes or goes. */
  rows: Readonly<Record<string, readonly PendingSend<Target>[]>>;
  /** Per local id. */
  status: Readonly<Record<string, SendStatus>>;
  /** Confirmed message id to the local id its row was shown under (bounded). */
  aliases: ReadonlyMap<string, string>;
}

export interface SendQueueDependencies<Target, Result> {
  keyOf(target: Target): string;
  send(target: Target, text: string): Promise<Result>;
  /** The sent message's page key in the response. */
  confirmationIdOf(result: Result): string;
  /** A send was confirmed (refresh the page, report delivery). */
  onSent(target: Target, result: Result): void;
  errorCodeOf(error: unknown): string;
  now(): number;
  newLocalId(): string;
  /** Trace hooks (latency instrumentation); no-ops unless tracing. */
  trace?(event: string, fields: Record<string, unknown>): void;
}

export interface SendQueue<Target> {
  store: StoreApi<SendQueueState<Target>>;
  /** Queues `text` for `target` and starts sending; returns the row's local id. */
  enqueue(target: Target, text: string): string;
  /** Sends a failed row again (and what waited behind it). */
  retry(localId: string): void;
  /** Drops a failed or waiting row; what waited behind it goes on. */
  discard(localId: string): void;
  /** Removes the sent rows whose messages `confirmedIds` (the page's message ids) now holds. */
  settle(key: string, confirmedIds: ReadonlySet<string>): void;
}

/** How many confirmed ids keep their local key (a row keeps its identity long after it settled). */
export const SEND_ALIASES = 500;

const NO_ROWS: readonly never[] = [];

export function emptySendQueueState<Target>(): SendQueueState<Target> {
  return { rows: {}, status: {}, aliases: new Map() };
}

export function createSendQueue<Target, Result>(
  dependencies: SendQueueDependencies<Target, Result>,
): SendQueue<Target> {
  const store = createStore<SendQueueState<Target>>()(() => emptySendQueueState<Target>());
  const draining = new Set<string>();

  function setStatus(localId: string, status: SendStatus) {
    store.setState((state) => ({ status: { ...state.status, [localId]: status } }));
  }

  function rowOf(localId: string): PendingSend<Target> | undefined {
    for (const rows of Object.values(store.getState().rows)) {
      const row = rows.find((candidate) => candidate.localId === localId);
      if (row !== undefined) return row;
    }
    return undefined;
  }

  function remove(key: string, localIds: ReadonlySet<string>) {
    if (localIds.size === 0) return;
    store.setState((state) => {
      const rows = (state.rows[key] ?? NO_ROWS).filter((row) => !localIds.has(row.localId));
      const status = { ...state.status };
      for (const localId of localIds) delete status[localId];
      const nextRows = { ...state.rows };
      if (rows.length === 0) delete nextRows[key];
      else nextRows[key] = rows;
      return { rows: nextRows, status };
    });
  }

  /**
   * Marks `row` sent with `result`, the backend's answer, then tells the owner. A hook that throws
   * here (a page refresh, a listener) changes nothing: the message is committed. An answer without
   * a usable id leaves no row to settle on, so the row goes; the page shows it.
   */
  function confirmSent(row: PendingSend<Target>, started: number, result: Result) {
    const { key, localId } = row;
    let confirmationId: string;
    try {
      confirmationId = dependencies.confirmationIdOf(result);
    } catch {
      remove(key, new Set([localId]));
      return;
    }
    store.setState((state) => {
      const aliases = new Map(state.aliases);
      aliases.set(confirmationId, localId);
      while (aliases.size > SEND_ALIASES) {
        const oldest = aliases.keys().next().value;
        if (oldest === undefined) break;
        aliases.delete(oldest);
      }
      // A row discarded meanwhile has no status to set.
      if (state.status[localId] === undefined) return { aliases };
      return {
        aliases,
        status: { ...state.status, [localId]: { state: "sent", errorCode: null, confirmationId } },
      };
    });
    try {
      dependencies.trace?.("send.done", {
        key,
        localId,
        id8: confirmationId.slice(0, 8),
        ms: dependencies.now() - started,
      });
      dependencies.onSent(row.target, result);
    } catch {
      // The row stays sent: its message is committed, and the page shows it on its next read.
    }
  }

  /** Sends the key's rows one by one, in order; a failure stops the loop until retried or discarded. */
  async function drain(key: string) {
    if (draining.has(key)) return;
    draining.add(key);
    try {
      for (;;) {
        const { rows, status } = store.getState();
        const waiting = (rows[key] ?? NO_ROWS).filter((row) => {
          const state = status[row.localId]?.state;
          return state === "queued" || state === "failed";
        });
        const next = waiting[0];
        if (next === undefined || status[next.localId]?.state !== "queued") return;
        setStatus(next.localId, { state: "sending", errorCode: null, confirmationId: null });
        const started = dependencies.now();
        dependencies.trace?.("send.start", { key, localId: next.localId });
        let result: Result;
        try {
          result = await dependencies.send(next.target, next.text);
        } catch (error) {
          const errorCode = dependencies.errorCodeOf(error);
          dependencies.trace?.("send.failed", { key, localId: next.localId, errorCode });
          if (store.getState().status[next.localId] !== undefined) {
            setStatus(next.localId, { state: "failed", errorCode, confirmationId: null });
          }
          return;
        }
        // SP-5: the backend answered, so the message is committed. Nothing after this point marks
        // the row failed -- a Retry would send it a second time.
        confirmSent(next, started, result);
      }
    } finally {
      draining.delete(key);
    }
  }

  return {
    store,
    enqueue(target, text) {
      const key = dependencies.keyOf(target);
      const localId = dependencies.newLocalId();
      const row: PendingSend<Target> = { localId, key, target, text, createdAtMs: dependencies.now() };
      store.setState((state) => ({
        rows: { ...state.rows, [key]: [...(state.rows[key] ?? NO_ROWS), row] },
        status: { ...state.status, [localId]: { state: "queued", errorCode: null, confirmationId: null } },
      }));
      void drain(key);
      return localId;
    },
    retry(localId) {
      const row = rowOf(localId);
      if (row === undefined || store.getState().status[localId]?.state !== "failed") return;
      setStatus(localId, { state: "queued", errorCode: null, confirmationId: null });
      void drain(row.key);
    },
    discard(localId) {
      const row = rowOf(localId);
      const state = store.getState().status[localId]?.state;
      if (row === undefined || (state !== "failed" && state !== "queued")) return;
      remove(row.key, new Set([localId]));
      void drain(row.key);
    },
    settle(key, confirmedIds) {
      const { rows, status } = store.getState();
      const settled = new Set<string>();
      for (const row of rows[key] ?? NO_ROWS) {
        const current = status[row.localId];
        if (confirmedBy(current, confirmedIds)) settled.add(row.localId);
      }
      remove(key, settled);
    },
  };
}

/** Whether a row was sent and its message is in `confirmedIds` (the page holds it). */
function confirmedBy(status: SendStatus | undefined, confirmedIds: ReadonlySet<string>): boolean {
  return status?.state === "sent" && status.confirmationId !== null && confirmedIds.has(status.confirmationId);
}

/** The rows shown for `key` (pure): the sent rows whose message the page already holds are gone. */
export function visiblePendingRows<Target>(
  rows: readonly PendingSend<Target>[],
  status: Readonly<Record<string, SendStatus>>,
  confirmedIds: ReadonlySet<string>,
): PendingSend<Target>[] {
  return rows.filter((row) => {
    const current = status[row.localId];
    return !confirmedBy(current, confirmedIds);
  });
}

/** The tick a pending row shows: queued, sending (also once sent, until the page holds it), or failed. */
export function sendTick(state: SendItemState): "queued" | "sending" | "failed" {
  switch (state) {
    case "queued":
      return "queued";
    case "sending":
    case "sent":
      return "sending";
    case "failed":
      return "failed";
  }
}

let localCounter = 0;

/** A local id for a pending row: unique in this session, never a backend id. */
export function nextLocalSendId(): string {
  localCounter += 1;
  return `local-${Date.now().toString(36)}-${localCounter}`;
}
