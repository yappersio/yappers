// The review queue's behaviour (test round 1, T34b), as a small store the view follows: what the
// backend holds for review, read when the section opens and again whenever the Space changes, and
// the two things a moderator does with a held message. Each row takes one action at a time; an
// approval of a revision that waits no more (edited, deleted, approved or gone meanwhile) says so and
// reads again instead of failing; Delete asks first through the shared confirm and is stale if the
// message left the queue while the question was open; an answer for a Space the queue has left is
// dropped. Everything it touches comes in through `ReviewQueueDeps`, so the tests run it on fakes.

import type { ScopedHeldMessage } from "../../bridge/scopedWordFilterBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import type { MessageCatalog } from "../../i18n/types";
import type { ConfirmRequest, ConfirmResult } from "../../shared/ui/overlay/confirmQueue";
import type { ToastOptions } from "../../shared/ui/overlay/toastQueue";

import type { ScopedActionResult } from "./scopedSpaceActions";
import { approvalNotice, HELD_GONE_CODE } from "./scopedWordFilterActions";

export interface QueueState {
  phase: "loading" | "ready" | "error";
  errorCode: string | null;
  held: readonly ScopedHeldMessage[];
  /** The create operation ids with an action out, and which. */
  busy: Readonly<Record<string, "approving" | "deleting">>;
}

export const INITIAL_QUEUE: QueueState = { phase: "loading", errorCode: null, held: [], busy: {} };

export interface ReviewQueueDeps {
  /** The Space's held messages, newest first. */
  list(): Promise<readonly ScopedHeldMessage[]>;
  approve(held: ScopedHeldMessage): Promise<ScopedActionResult>;
  remove(held: ScopedHeldMessage): Promise<ScopedActionResult>;
  confirm<R>(request: ConfirmRequest<R>): Promise<ConfirmResult<R>>;
  notify(toast: ToastOptions): void;
  text(): {
    section: MessageCatalog["wordFilter"]["section"];
    errors: MessageCatalog["scopedSpaces"];
  };
}

export interface ReviewQueue {
  getState(): QueueState;
  subscribe(listener: () => void): () => void;
  /** Reads the queue (a read already out reads once more when it ends). */
  read(): Promise<void>;
  /** Back to reading, for the retry after a first read that failed. */
  restart(): Promise<void>;
  approve(key: string): Promise<void>;
  remove(key: string): Promise<void>;
  /** Approves every listed message that still waits, one after the other, with one notice at the end. */
  approveMany(keys: readonly string[]): Promise<void>;
  /** Deletes the listed messages after one question naming how many, with one notice at the end. */
  removeMany(keys: readonly string[]): Promise<void>;
  /** The queue is on screen: it reads, and answers that land are kept. */
  start(): Promise<void>;
  /** The queue is gone (another Space, the section closed): nothing that lands later is kept. */
  stop(): void;
}

export function createReviewQueue(deps: ReviewQueueDeps): ReviewQueue {
  let state = INITIAL_QUEUE;
  let disposed = false;
  let reading = false;
  let readAgain = false;
  const listeners = new Set<() => void>();

  function set(next: QueueState) {
    if (disposed) return;
    state = next;
    for (const listener of [...listeners]) listener();
  }

  function setBusy(key: string, action: "approving" | "deleting" | null) {
    const busy = { ...state.busy };
    if (action === null) delete busy[key];
    else busy[key] = action;
    set({ ...state, busy });
  }

  function heldOf(key: string): ScopedHeldMessage | undefined {
    return state.held.find(({ message }) => message.createOperationId === key);
  }

  async function read(): Promise<void> {
    if (disposed) return;
    if (reading) {
      readAgain = true;
      return;
    }
    reading = true;
    try {
      const held = await deps.list();
      set({ ...state, phase: "ready", errorCode: null, held });
    } catch (error) {
      // A queue already read stays on screen; only a first read that failed is an error.
      if (state.phase !== "ready") {
        set({ ...state, phase: "error", errorCode: commandErrorCode(error) });
      }
    } finally {
      reading = false;
      if (readAgain && !disposed) {
        readAgain = false;
        void read();
      }
    }
  }

  async function approve(key: string): Promise<void> {
    const held = heldOf(key);
    if (held === undefined || held.message.review == null || state.busy[key] !== undefined) return;
    const { section, errors } = deps.text();
    setBusy(key, "approving");
    const result = await deps.approve(held);
    if (disposed) return;
    setBusy(key, null);
    deps.notify(approvalNotice(result, key, section, errors, () => void approve(key)));
    void read();
  }

  async function remove(key: string): Promise<void> {
    const held = heldOf(key);
    if (held === undefined || state.busy[key] !== undefined) return;
    const { section, errors } = deps.text();
    const answer = await deps.confirm({
      title: section.deleteConfirmTitle,
      description: section.deleteConfirmDetail,
      confirmLabel: section.deleteConfirmAction,
      tone: "danger",
      target: {
        key: `held-message:${key}`,
        // The message as the queue holds it now: approved, edited or deleted meanwhile, it is stale.
        isCurrent: () => !disposed && heldOf(key) !== undefined,
        invalidatedMessage: section.deleteGone,
      },
    });
    if (answer.status !== "confirmed" || disposed || state.busy[key] !== undefined) return;
    setBusy(key, "deleting");
    const result = await deps.remove(held);
    if (disposed) return;
    setBusy(key, null);
    if (result.ok) {
      deps.notify({ tone: "positive", title: section.deleted });
    } else {
      deps.notify({
        tone: "danger",
        title: section.deleteFailed,
        description: errors.errorMessage(result.errorCode),
        dedupeKey: `held-delete:${key}`,
        action: { label: errors.retry, onAction: () => void remove(key) },
      });
    }
    void read();
  }

  async function approveMany(keys: readonly string[]): Promise<void> {
    const targets = keys.flatMap((key) => {
      const held = heldOf(key);
      return held === undefined || held.message.review == null || state.busy[key] !== undefined
        ? []
        : [{ key, held }];
    });
    if (targets.length === 0) return;
    const { section } = deps.text();
    const busy = { ...state.busy };
    for (const { key } of targets) busy[key] = "approving";
    set({ ...state, busy });
    let approved = 0;
    let failed = 0;
    for (const { key, held } of targets) {
      const result = await deps.approve(held);
      if (disposed) return;
      setBusy(key, null);
      // A message that no longer waits was handled already: nothing to report for it.
      if (result.ok || result.errorCode === HELD_GONE_CODE) approved += 1;
      else failed += 1;
    }
    deps.notify(
      failed === 0
        ? { tone: "positive", title: section.approvedMany(approved) }
        : { tone: "danger", title: section.approveManyPartial(approved, failed), dedupeKey: "held-approve-many" },
    );
    void read();
  }

  async function removeMany(keys: readonly string[]): Promise<void> {
    const wanted = keys.filter((key) => heldOf(key) !== undefined && state.busy[key] === undefined);
    if (wanted.length === 0) return;
    const { section } = deps.text();
    const answer = await deps.confirm({
      title: section.deleteManyConfirmTitle(wanted.length),
      description: section.deleteConfirmDetail,
      confirmLabel: section.deleteManyConfirmAction(wanted.length),
      tone: "danger",
      target: {
        key: `held-messages:${wanted.join(",")}`,
        // Approved, edited or deleted meanwhile, a message is no longer the one asked about.
        isCurrent: () => !disposed && wanted.every((key) => heldOf(key) !== undefined),
        invalidatedMessage: section.deleteGone,
      },
    });
    if (answer.status !== "confirmed" || disposed) return;
    const targets = wanted.flatMap((key) => {
      const held = heldOf(key);
      return held === undefined || state.busy[key] !== undefined ? [] : [{ key, held }];
    });
    const busy = { ...state.busy };
    for (const { key } of targets) busy[key] = "deleting";
    set({ ...state, busy });
    let deleted = 0;
    let failed = 0;
    for (const { key, held } of targets) {
      const result = await deps.remove(held);
      if (disposed) return;
      setBusy(key, null);
      if (result.ok) deleted += 1;
      else failed += 1;
    }
    deps.notify(
      failed === 0
        ? { tone: "positive", title: section.deletedMany(deleted) }
        : { tone: "danger", title: section.deleteManyPartial(deleted, failed), dedupeKey: "held-delete-many" },
    );
    void read();
  }

  return {
    getState: () => state,
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    read,
    restart() {
      set(INITIAL_QUEUE);
      return read();
    },
    approve,
    remove,
    approveMany,
    removeMany,
    start() {
      disposed = false;
      return read();
    },
    stop() {
      disposed = true;
      reading = false;
      readAgain = false;
    },
  };
}
