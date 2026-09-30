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
import { HELD_GONE_CODE } from "./scopedWordFilterActions";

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
      if (state.phase !== "ready") set({ ...state, phase: "error", errorCode: commandErrorCode(error) });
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
    if (result.ok) {
      deps.notify({ tone: "positive", title: section.approved });
    } else if (result.errorCode === HELD_GONE_CODE) {
      deps.notify({ tone: "info", title: section.approveGone });
    } else {
      deps.notify({
        tone: "danger",
        title: section.approveFailed,
        description: errors.errorMessage(result.errorCode),
        dedupeKey: `held-approve:${key}`,
        action: { label: errors.retry, onAction: () => void approve(key) },
      });
    }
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
