// The confirmation service's queue (design-system 7.5), pure of React:
// requests wait first in, first out; the host shows the head; every promise
// resolves exactly once and never rejects; a host that goes away resolves
// every waiting request `cancelled`.

import type { ReactNode } from "react";

export type ConfirmTone = "neutral" | "danger";

export type ConfirmActionResult<R> = { ok: true; value?: R } | { ok: false; message: string };

export interface ConfirmRequest<R = void> {
  /** A question naming the object: "Delete this message?" */
  title: string;
  /** Let a long title wrap instead of cutting it at a narrow width. */
  titleWrap?: boolean;
  /** Consequence and scope, always present. */
  description: string;
  /** What exactly will change. */
  details?: ReactNode;
  /** Verb and object: "Delete message", never "OK" or "Yes". */
  confirmLabel: string;
  /** Default: the common catalog's Cancel. */
  cancelLabel?: string;
  tone?: ConfirmTone;
  /** Irreversible, high impact: the confirm button waits for this exact text (NFC, case-sensitive). */
  typeToConfirm?: { expected: string; prompt: string };
  /** Default: cancel for danger, confirm for neutral. */
  initialFocus?: "cancel" | "confirm";
  /** Only message delete: Shift+click skips the dialog (the caller passes the click as `from`). */
  allowShiftSkip?: boolean;
  /** Runs while the dialog stays open, busy; a failure message shows in its feedback slot. */
  action?: (signal: AbortSignal, password?: string) => Promise<ConfirmActionResult<R>>;
  /** A short-lived password entry, owned and cleared by the confirmation host. */
  password?: { label: string; revealLabel: string };
  /** Stale-target guard, re-checked on store changes; `invalidatedMessage` explains in a toast. */
  target?: { key: string; isCurrent(): boolean; invalidatedMessage?: string };
}

export type ConfirmResult<R> =
  | { status: "confirmed"; value?: R }
  | { status: "cancelled" }
  | { status: "invalidated" };

export interface QueuedConfirm {
  readonly id: number;
  readonly request: ConfirmRequest<unknown>;
  /** Resolves the request's promise; later calls do nothing. */
  settle(result: ConfirmResult<unknown>): void;
}

export interface ConfirmQueue {
  enqueue<R>(request: ConfirmRequest<R>): Promise<ConfirmResult<R>>;
  /** The request on screen, or null. */
  head(): QueuedConfirm | null;
  /** How many requests wait, the head included. */
  size(): number;
  /** Resolves the head and moves on. Stale ids are ignored. */
  settle(id: number, result: ConfirmResult<unknown>): void;
  /** Resolves every request `cancelled` (the host unmounted). */
  drain(): void;
  subscribe(listener: () => void): () => void;
}

export function createConfirmQueue(): ConfirmQueue {
  const waiting: QueuedConfirm[] = [];
  const listeners = new Set<() => void>();
  let nextId = 1;

  function notify() {
    for (const listener of [...listeners]) listener();
  }

  return {
    enqueue<R>(request: ConfirmRequest<R>) {
      return new Promise<ConfirmResult<R>>((resolve) => {
        let settled = false;
        const entry: QueuedConfirm = {
          id: nextId,
          request: request as ConfirmRequest<unknown>,
          settle(result) {
            if (settled) return;
            settled = true;
            resolve(result as ConfirmResult<R>);
          },
        };
        nextId += 1;
        waiting.push(entry);
        notify();
      });
    },
    head: () => waiting[0] ?? null,
    size: () => waiting.length,
    settle(id, result) {
      const head = waiting[0];
      if (head === undefined || head.id !== id) return;
      waiting.shift();
      head.settle(result);
      notify();
    },
    drain() {
      if (waiting.length === 0) return;
      for (const entry of waiting.splice(0)) entry.settle({ status: "cancelled" });
      notify();
    },
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
}

/** Type-to-confirm compares NFC-normalised, case-sensitive text. */
export function typedTextMatches(typed: string, expected: string): boolean {
  return typed.normalize("NFC") === expected.normalize("NFC");
}

/** The button that takes focus when the dialog opens. */
export function confirmInitialFocus(request: Pick<ConfirmRequest<unknown>, "initialFocus" | "tone">): "cancel" | "confirm" {
  return request.initialFocus ?? (request.tone === "danger" ? "cancel" : "confirm");
}
