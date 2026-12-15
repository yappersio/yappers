// THE SEND QUEUE'S INVARIANTS (G0). Every path that takes a text message from
// a composer to the network -- Enter, Retry, Discard, a restart's reload --
// keeps all five; `sendQueue.invariants.test.ts` drives the real modules
// through the risky sequences and checks them after every step.
//
// 1. Order per conversation. A conversation's messages are kept natively,
//    sent and reloaded in the order their Enter came: submissions wait for
//    the earlier ones to be kept or refused (`composer/textSend.ts`), rows
//    send one at a time in order, a failed row holds the later ones, and a
//    restart's rows go before this session's.
// 2. Exactly once by request id. A kept message has one send request id; the
//    native store keeps a request once and a committed request answers with
//    its message instead of sending another; the queue holds a request in one
//    row at most. A refused keep that may have committed leaves its id with
//    the conversation: the same intent goes under it again, and before any
//    other intent is kept the old request is discarded natively. Erasing
//    the returned text also starts that discard, without another Enter.
// 3. The draft lets go only after the device accepted. Enter locks the text
//    in the conversation's draft (`composer/conversationDrafts.ts`); it leaves
//    the draft once `submit` resolves (the native write is done) and is draft
//    text again when refused. At no moment is a message in neither place.
// 4. Redaction at the one send boundary. A channel message's references are
//    completed by `redactReferences` (`scopedSpaces/sendRedaction.ts`) when it
//    is kept and when it is sent: a private channel's "#name" always carries
//    its span, and the send waits for the Space's channel list before a
//    "#name" no span covers goes out. Unchecked names must resolve to a
//    channel unless the reader explicitly confirms unmatched text on Retry.
// 5. References persist with the intent. The kept intent holds every channel
//    span (`sendIntents.ts`, refused rather than kept short), so a restart
//    sends exactly what Enter would have sent.
//
// The message send queue (MC3 finding F2: "nothing the user types is ever
// lost"). A composer hands its text over once it is kept; the queue sends
// each target's messages one at a time, in the order they were written,
// whatever the composer does meanwhile (another message, a channel switch).
// Every message waiting or on its way shows as a pending row in its timeline
// (the owner renders `rows` and `status`); a failed one stays, and blocks the
// ones after it so the order holds, until the reader retries or discards it.
// A sent row stays until the timeline's own page holds the message (`settle`),
// and `aliases` keeps the confirmed message's key on the pending row's local
// id, so the row keeps its place and its identity when it turns confirmed.
//
// FE-02: a queue with `durability` keeps each message natively before sending it
// (`submit`): the message's send request -- its target and text
// under a random request id -- is sealed on this device and outlives a quit or
// a crash. The send names the request, so the commit drops it in the same write
// and a retry of a request that committed answers with that message instead of
// sending another. A failure, a retry and a discard are recorded on the kept
// row, and after a restart `hydrate` puts the kept rows back in their order.
// Queued records resume automatically; failed records and persisted cancellation
// markers stay blocked until the user retries the appropriate action.
// A queue that starts `heldAtStart` sends nothing until `release`: the launch
// reload of the kept messages ends first, so a kept row never goes out after a
// row written meanwhile. A submitted row waits for its native write before
// sending. When the write fails the row goes and `submit` rejects: nothing
// goes out that a restart would not find again, and the composer gives the
// draft back (`features/composer/textSend.ts`).
//
// A failure the backend calls `transient` (the Space is still applying a
// permission change) is tried again a few times after a short wait, the row
// showing as sending meanwhile, before it fails like any other.
//
// Pure of React: a zustand vanilla store per queue, module-level in its
// owners, so it outlives the composer and the timeline that show it.

import { createStore, type StoreApi } from "zustand/vanilla";

export type SendItemState = "queued" | "sending" | "sent" | "failed";

/** One message the reader wrote, as the queue holds it. */
export interface PendingSend<Target> {
  localId: string;
  /** The send request that keeps it natively until it commits (FE-02); null when only this queue holds it. */
  requestId: string | null;
  /** The target's key (a channel, a conversation). */
  key: string;
  target: Target;
  text: string;
  createdAtMs: number;
}

export const SEND_DISCARD_FAILED = "send_discard_failed";

export interface SendStatus {
  /** Acknowledged by the reader for this attempt only. Never persisted. */
  confirmedError?: string;
  /** Cancellation owns this row until deletion is acknowledged; Send again is forbidden. */
  discard?: "pending" | "failed";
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

/**
 * Where a queue keeps its messages beyond this session (FE-02): the native
 * store, sealed on this device. Deletion must be acknowledged before a row leaves.
 */
export interface SendQueueDurability<Target> {
  /** Whether a message for `target` is kept (a message with picked files is not: its files are this session's). */
  keeps(target: Target): boolean;
  newRequestId(): string;
  /** Keeps the message; rejects when it could not be kept, and then nothing is queued. */
  put(requestId: string, target: Target, text: string): Promise<void>;
  mark(requestId: string, failed: boolean, errorCode: string | null): Promise<unknown>;
  discard(requestId: string): Promise<unknown>;
}

/** A kept message put back after a restart (FE-02), as the native store returned it. */
export interface HydratedSend<Target> {
  requestId: string;
  target: Target;
  text: string;
  createdAtMs: number;
  state: "queued" | "failed";
  errorCode: string | null;
}

export interface SendQueueDependencies<Target, Result> {
  keyOf(target: Target): string;
  /** Sends one message; `requestId` names its kept send request, null for one this queue alone holds. */
  send(target: Target, text: string, requestId: string | null, confirmedError?: string): Promise<Result>;
  /** The sent message's page key in the response. */
  confirmationIdOf(result: Result): string;
  /** A send was confirmed (refresh the page, report delivery). */
  onSent(target: Target, result: Result): void;
  errorCodeOf(error: unknown): string;
  /** Whether a failure with this code goes away by itself, so the send is tried again. */
  transient?(errorCode: string): boolean;
  /** Waits `ms` before such a retry (tests pass their own). */
  wait?(ms: number): Promise<void>;
  now(): number;
  newLocalId(): string;
  /** Trace hooks (latency instrumentation); no-ops unless tracing. */
  trace?(event: string, fields: Record<string, unknown>): void;
  /** Keeps the messages natively (FE-02); without it, only this session holds them. */
  durability?: SendQueueDurability<Target>;
  /** Sends nothing until `release` (FE-02: the launch reload of the kept messages comes first). */
  heldAtStart?: boolean;
}

export interface SendQueue<Target> {
  store: StoreApi<SendQueueState<Target>>;
  /** A local submit or manual retry for this chat. Restored rows and delivery acknowledgements stay quiet. */
  onLocalSend(key: string, listener: () => void): () => void;
  /** Queues `text` for `target` and starts sending; returns the row's local id. Only this session holds it. */
  enqueue(target: Target, text: string): string;
  /**
   * Shows a pending row while native storage saves the send (FE-02) under `requestId` (a new one
   * when absent). Resolves to the local id once the write succeeds. When storage rejects the send,
   * removes the pending row and rejects so the caller can preserve the draft. Submitting a request
   * id kept or sent already is the same request: native storage keeps it once and its send answers
   * with the message it committed, so it never goes out twice.
   */
  submit(target: Target, text: string, requestId?: string): Promise<string>;
  /**
   * A request id the composer gave up on (`textSend.ts`): unless a row holds it, it is discarded
   * natively. Resolves once that is acknowledged (also when nothing was kept); rejects when it fails.
   */
  forget(requestId: string): Promise<void>;
  /** Puts kept messages back after a restart, before the rows this session wrote, skipping any already here. */
  hydrate(sends: readonly HydratedSend<Target>[]): void;
  /** Sends nothing more until `release`; a send already on its way finishes. Rows still queue. */
  hold(): void;
  /** Sends again, every target's rows in their order. */
  release(): void;
  /** Sends a failed row again (and what waited behind it). */
  retry(localId: string, confirmedError?: string): void;
  /** Durable deletion is acknowledged first; rejection keeps the row blocked for another discard. */
  discard(localId: string): Promise<boolean>;
  /** Removes the sent rows whose messages `confirmedIds` (the page's message ids) now holds. */
  settle(key: string, confirmedIds: ReadonlySet<string>): void;
}

/** How many confirmed ids keep their local key (a row keeps its identity long after it settled). */
export const SEND_ALIASES = 500;

const NO_ROWS: readonly never[] = [];

/** The waits before each retry of a transient failure; after the last, the row fails. */
export const TRANSIENT_RETRY_DELAYS_MS: readonly number[] = [500, 1_000, 2_000];

function delay(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

export function emptySendQueueState<Target>(): SendQueueState<Target> {
  return { rows: {}, status: {}, aliases: new Map() };
}

export function createSendQueue<Target, Result>(
  dependencies: SendQueueDependencies<Target, Result>,
): SendQueue<Target> {
  const store = createStore<SendQueueState<Target>>()(() => emptySendQueueState<Target>());
  const localSends = new Set<(key: string) => void>();
  const draining = new Set<string>();
  // Transient retries a row has had, by local id; cleared once it is sent or fails.
  const transientRetries = new Map<string, number>();
  let held = dependencies.heldAtStart === true;
  const writes = new Map<string, Promise<unknown>>();
  const requests = new Map<string, PendingSend<Target>>();
  const local = new Map<string, PendingSend<Target>>();
  // A startup snapshot can include a write whose acknowledgement was lost, even
  // after a replacement has deleted it. The composer owns those requests until
  // this read has been reconciled.
  const changedDuringLoad = new Set<string>();
  // A failed keep may have committed. Until retry or deletion succeeds,
  // even a later owner remount must leave it to the composer.
  const uncertain = new Set<string>();
  // Per local id: settles after the write has completed or the rejected row has been removed.
  const keepings = new Map<string, Promise<void>>();
  const discards = new Map<string, Promise<boolean>>();

  function setStatus(localId: string, status: SendStatus) {
    store.setState((state) => ({ status: { ...state.status, [localId]: status } }));
  }

  function index(row: PendingSend<Target>) {
    local.set(row.localId, row);
    if (row.requestId !== null) requests.set(row.requestId, row);
    return row;
  }

  function remove(key: string, localIds: ReadonlySet<string>) {
    if (localIds.size === 0) return;
    for (const id of localIds) {
      const row = local.get(id);
      if (row?.requestId != null) {
        requests.delete(row.requestId);
        if (held) changedDuringLoad.add(row.requestId);
      }
      local.delete(id);
    }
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
        if (held) return;
        const { rows, status } = store.getState();
        const next = (rows[key] ?? NO_ROWS).find((row) => {
          const state = status[row.localId]?.state;
          return state === "queued" || state === "failed";
        });
        if (next === undefined || status[next.localId]?.state !== "queued") return;
        // A message still being kept natively waits for it, so its send finds its kept request.
        const keeping = keepings.get(next.localId);
        if (keeping !== undefined) {
          await keeping;
          keepings.delete(next.localId);
          // Held, discarded or settled meanwhile: look again.
          continue;
        }
        setStatus(next.localId, { state: "sending", errorCode: null, confirmationId: null });
        const started = dependencies.now();
        dependencies.trace?.("send.start", { key, localId: next.localId });
        let result: Result;
        try {
          const confirmed = status[next.localId]?.confirmedError;
          result = await dependencies.send(next.target, next.text, next.requestId, ...(confirmed ? [confirmed] : []));
        } catch (error) {
          const errorCode = dependencies.errorCodeOf(error);
          dependencies.trace?.("send.failed", { key, localId: next.localId, errorCode });
          const retries = transientRetries.get(next.localId) ?? 0;
          const wait = TRANSIENT_RETRY_DELAYS_MS[retries];
          if (wait !== undefined && dependencies.transient?.(errorCode) === true) {
            transientRetries.set(next.localId, retries + 1);
            await (dependencies.wait ?? delay)(wait);
            // A row discarded meanwhile is gone; the loop goes on with the next.
            if (store.getState().status[next.localId]?.state === "sending") {
              setStatus(next.localId, { state: "queued", errorCode: null, confirmationId: null });
            }
            continue;
          }
          transientRetries.delete(next.localId);
          if (store.getState().status[next.localId] !== undefined) {
            keep((durability) => durability.mark(next.requestId ?? "", true, errorCode), next);
            setStatus(next.localId, { state: "failed", errorCode, confirmationId: null });
          }
          return;
        }
        // SP-5: the backend answered, so the message is committed. Nothing after this point marks
        // the row failed -- a Retry would send it a second time.
        transientRetries.delete(next.localId);
        confirmSent(next, started, result);
      }
    } finally {
      draining.delete(key);
    }
  }

  /** Serialize status writes and deletion for one durable request, including failed writes. */
  function persist(row: PendingSend<Target>, change: (durability: SendQueueDurability<Target>) => Promise<unknown>): Promise<unknown> {
    const requestId = row.requestId!;
    const operation = (writes.get(requestId) ?? Promise.resolve()).catch(() => undefined).then(() => {
      if (local.get(row.localId) !== row) throw { code: "send_target_changed" };
      return change(dependencies.durability!);
    });
    writes.set(requestId, operation);
    const clean = () => { if (writes.get(requestId) === operation) writes.delete(requestId); };
    void operation.then(clean, clean);
    return operation;
  }

  function keep(change: (durability: SendQueueDurability<Target>) => Promise<unknown>, row: PendingSend<Target>) {
    if (dependencies.durability === undefined || row.requestId === null) return;
    void persist(row, change).catch(() => undefined);
  }

  function queue(target: Target, text: string, requestId: string | null, keeping?: Promise<void>): string {
    const key = dependencies.keyOf(target);
    const localId = dependencies.newLocalId();
    const row = index({ localId, requestId, key, target, text, createdAtMs: dependencies.now() });
    if (keeping !== undefined) keepings.set(localId, keeping);
    store.setState((state) => ({
      rows: { ...state.rows, [key]: [...(state.rows[key] ?? NO_ROWS), row] },
      status: { ...state.status, [localId]: { state: "queued", errorCode: null, confirmationId: null } },
    }));
    void drain(key);
    for (const notify of localSends) notify(key);
    return localId;
  }

  const sendQueue: SendQueue<Target> = {
    store,
    onLocalSend(key, listener) {
      const notify = (sent: string) => { if (sent === key) listener(); };
      localSends.add(notify);
      return () => { localSends.delete(notify); };
    },
    enqueue(target, text) {
      return queue(target, text, null);
    },
    async submit(target, text, given) {
      const durability = dependencies.durability;
      if (durability === undefined || !durability.keeps(target)) return queue(target, text, null);
      const requestId = given ?? durability.newRequestId();
      // The same request submitted again while its row is here is that row.
      const existing = requests.get(requestId);
      if (existing !== undefined) {
        if (keepings.has(existing.localId)) await writes.get(requestId);
        return existing.localId;
      }
      // A refused write may already be on disk. Block automatic delivery
      // before returning editable text, even if erasure races a crash.
      const write = durability.put(requestId, target, text).then(async () => {
        // An idempotent put leaves a previous failure marker in place.
        if (uncertain.has(requestId)) await durability.mark(requestId, false, null);
      }).catch(async error => {
        await durability.mark(requestId, true, dependencies.errorCodeOf(error)).catch(() => undefined);
        throw error;
      });
      const keeping = write.then(
        () => { uncertain.delete(requestId); },
        () => {
          uncertain.add(requestId);
          remove(dependencies.keyOf(target), new Set([localId]));
        },
      );
      writes.set(requestId, write);
      const localId = queue(target, text, requestId, keeping);
      void keeping.then(() => {
        keepings.delete(localId);
        if (writes.get(requestId) === write) writes.delete(requestId);
      });
      await write;
      return localId;
    },
    async forget(requestId) {
      const durability = dependencies.durability;
      if (durability === undefined) return;
      const row = requests.get(requestId);
      if (row) {
        if (!store.getState().status[row.localId]?.discard) return;
        const deleted = await sendQueue.discard(row.localId).catch(() => false);
        if (!deleted) throw { code: SEND_DISCARD_FAILED };
        return;
      }
      uncertain.add(requestId);
      const writing = writes.get(requestId);
      if (writing) await writing.catch(() => undefined);
      // Like explicit discard, leave a retry-discard marker if deletion fails.
      await durability.mark(requestId, true, SEND_DISCARD_FAILED).catch(() => undefined);
      try {
        await durability.discard(requestId);
      } catch {
        throw { code: SEND_DISCARD_FAILED };
      }
      // A reload can start after forget did and still list the deleted row.
      if (held) changedDuringLoad.add(requestId);
      uncertain.delete(requestId);
    },
    hydrate(sends) {
      const state = store.getState();
      const kept: Record<string, PendingSend<Target>[]> = {};
      const status = { ...state.status };
      for (const send of sends) {
        if (requests.has(send.requestId) || uncertain.has(send.requestId) || changedDuringLoad.has(send.requestId)) continue;
        const key = dependencies.keyOf(send.target);
        const localId = dependencies.newLocalId();
        (kept[key] ??= []).push(index({
          localId,
          requestId: send.requestId,
          key,
          target: send.target,
          text: send.text,
          createdAtMs: send.createdAtMs,
        }));
        status[localId] = send.errorCode === SEND_DISCARD_FAILED
          ? { state: "failed", discard: "failed", errorCode: SEND_DISCARD_FAILED, confirmationId: null }
          : send.state === "failed"
            ? { state: "failed", errorCode: send.errorCode, confirmationId: null }
            : { state: "queued", errorCode: null, confirmationId: null };
      }
      const keys = Object.keys(kept);
      if (keys.length === 0) return;
      const rows = { ...state.rows };
      for (const key of keys) rows[key] = [...(kept[key] ?? NO_ROWS), ...(rows[key] ?? NO_ROWS)];
      store.setState({ rows, status });
      for (const key of keys) void drain(key);
    },
    hold() {
      held = true;
    },
    release() {
      if (!held) return;
      held = false;
      changedDuringLoad.clear();
      for (const key of Object.keys(store.getState().rows)) void drain(key);
    },
    retry(localId, confirmedError) {
      const row = local.get(localId);
      const status = store.getState().status[localId];
      if (row === undefined || status?.state !== "failed" || status.discard !== undefined) return;
      if (confirmedError !== undefined && status.errorCode !== confirmedError) return;
      keep((durability) => durability.mark(row.requestId ?? "", false, null), row);
      setStatus(localId, { state: "queued", errorCode: null, confirmationId: null, ...(confirmedError && { confirmedError }) });
      void drain(row.key);
      for (const notify of localSends) notify(row.key);
    },
    discard(localId) {
      const pending = discards.get(localId);
      if (pending) return pending;
      const row = local.get(localId);
      const state = store.getState().status[localId]?.state;
      if (row === undefined || (state !== "failed" && state !== "queued")) return Promise.resolve(false);
      if (row.requestId === null) {
        remove(row.key, new Set([localId]));
        void drain(row.key);
        return Promise.resolve(true);
      }
      const operation = persist(row, async durability => {
        // Preserve a cancellation marker where possible, but still try deletion if this write fails.
        await durability.mark(row.requestId!, true, SEND_DISCARD_FAILED).catch(() => undefined);
        if (local.get(localId) !== row) throw { code: "send_target_changed" };
        await durability.discard(row.requestId!);
      }).then(() => {
        if (local.get(localId) !== row) return false;
        remove(row.key, new Set([localId]));
        void drain(row.key);
        return true;
      }, error => {
        if (local.get(localId) === row) setStatus(localId, { state: "failed", discard: "failed",
          errorCode: dependencies.errorCodeOf(error), confirmationId: null });
        throw error;
      });
      discards.set(localId, operation);
      setStatus(localId, { state: "failed", discard: "pending", errorCode: null, confirmationId: null });
      const clean = () => { if (discards.get(localId) === operation) discards.delete(localId); };
      void operation.then(clean, clean);
      return operation;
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
  return sendQueue;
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
