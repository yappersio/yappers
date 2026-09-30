// The toast service (design-system 7.6): `toast.show`, `update`, `dismiss`
// and `promise`, usable from anywhere (no hook). One store, one timer for the
// earliest expiry (none while nothing runs), paused while the pointer or
// focus is in the deck, the window is hidden or blurred, or a modal is open.
// A toast raised while a modal dialog with a feedback slot is open goes to
// that slot instead. The viewport sits in the stage's bottom-end corner:
// `setToastAnchor` is how the shell (P2A) publishes the stage rectangle;
// until it does, the viewport's corner is the window's.

import { createStore } from "zustand/vanilla";

import { uiSound } from "../../../app/sounds/uiSounds";
import { announceMessage } from "../primitive/liveAnnouncer";
import { layerStack } from "./layerStack";
import {
  EMPTY_DECK,
  dismissToast,
  expireToasts,
  nextExpiry,
  pauseToasts,
  removeToast,
  resumeToasts,
  showToast,
  updateToast,
  type ToastDeckState,
  type ToastOptions,
  type ToastTone,
} from "./toastQueue";
import { getLayerRoots } from "./useLayerRoot";

export type { ToastAction, ToastOptions, ToastTone } from "./toastQueue";

export type ToastId = string;

/** A toast's words; `promise` takes one per outcome. */
export interface ToastContent {
  title: string;
  description?: string;
}

/** Why the deck is paused; the deck runs only when no reason holds. */
export type ToastPauseReason = "hover" | "focus" | "hidden" | "blur" | "modal";

/** A dialog's feedback slot that takes the toasts raised while it is the top live modal. */
export interface ModalFeedbackSink {
  /** False once its dialog is closing: toasts then go to the deck. */
  isLive(): boolean;
  show(id: ToastId, options: ToastOptions): void;
  update(id: ToastId, patch: Partial<ToastOptions>): void;
  dismiss(id: ToastId): void;
}

export const toastStore = createStore<ToastDeckState>()(() => EMPTY_DECK);

let nextId = 1;
let timer: number | null = null;
const pauseReasons = new Set<ToastPauseReason>();
const sinks: { id: number; sink: ModalFeedbackSink }[] = [];
/** Toast ids that went to a dialog's feedback slot, and which slot. */
const routed = new Map<ToastId, ModalFeedbackSink>();

function now(): number {
  return performance.now();
}

function set(next: ToastDeckState): void {
  toastStore.setState(next, true);
  schedule();
}

function schedule(): void {
  if (timer !== null) window.clearTimeout(timer);
  timer = null;
  const at = nextExpiry(toastStore.getState());
  if (at === null) return;
  timer = window.setTimeout(expire, Math.max(0, at - now()));
}

function expire(): void {
  timer = null;
  const result = expireToasts(toastStore.getState(), now());
  set(result.state);
  for (const toast of result.expired) toast.options.onDismiss?.();
}

/**
 * Every toast is read out through the app's one live region (design-system
 * 6.45): assertively for danger, politely otherwise; the deck's toasts are
 * not live regions of their own.
 */
function announceToast(options: Pick<ToastOptions, "tone" | "title" | "description">): void {
  const message = options.description === undefined ? options.title : `${options.title}. ${options.description}`;
  announceMessage(message, { politeness: options.tone === "danger" ? "assertive" : "polite" });
}

/** An error or a success is heard as well as read (interface sounds); the other tones are silent. */
function soundToast(tone: ToastTone): void {
  if (tone === "danger") uiSound("errorToast");
  else if (tone === "positive") uiSound("successToast");
}

function topSink(): ModalFeedbackSink | null {
  if (layerStack.modalDepth() === 0) return null;
  for (let index = sinks.length - 1; index >= 0; index -= 1) {
    const sink = sinks[index]!.sink;
    if (sink.isLive()) return sink;
  }
  return null;
}

export const toast = {
  show(options: ToastOptions): ToastId {
    const id = `toast-${nextId}`;
    nextId += 1;
    soundToast(options.tone);
    const sink = topSink();
    if (sink !== null) {
      routed.set(id, sink);
      sink.show(id, options);
      return id;
    }
    const result = showToast(toastStore.getState(), id, options, now());
    set(result.state);
    announceToast(options);
    return result.id;
  },
  update(id: ToastId, patch: Partial<ToastOptions>): void {
    const sink = routed.get(id);
    if (sink !== undefined) {
      sink.update(id, patch);
      return;
    }
    const before = toastStore.getState().toasts.find((record) => record.id === id && !record.closing);
    set(updateToast(toastStore.getState(), id, patch, now()));
    // A new outcome (a promise settling, a retry) is news; a same-words refresh is not.
    if (before !== undefined && (patch.tone !== undefined || patch.title !== undefined)) {
      const next = { ...before.options, ...patch };
      if (next.tone !== before.options.tone) soundToast(next.tone);
      if (next.tone !== before.options.tone || next.title !== before.options.title) announceToast(next);
    }
  },
  dismiss(id: ToastId): void {
    const sink = routed.get(id);
    if (sink !== undefined) {
      routed.delete(id);
      sink.dismiss(id);
      return;
    }
    set(dismissToast(toastStore.getState(), id));
  },
  /** A progress toast while `promise` runs, then its outcome; a toast dismissed meanwhile stays gone. */
  promise<T>(
    promise: Promise<T>,
    content: {
      pending: ToastContent;
      success: ToastContent | ((value: T) => ToastContent);
      error: ToastContent | ((error: unknown) => ToastContent);
    },
  ): ToastId {
    const id = toast.show({ tone: "progress", ...content.pending });
    const settle = (tone: "positive" | "danger", words: ToastContent) => {
      const present =
        routed.has(id) || toastStore.getState().toasts.some((record) => record.id === id && !record.closing);
      if (present) toast.update(id, { tone, title: words.title, description: words.description });
    };
    promise.then(
      (value) => settle("positive", typeof content.success === "function" ? content.success(value) : content.success),
      (error: unknown) => settle("danger", typeof content.error === "function" ? content.error(error) : content.error),
    );
    return id;
  },
};

/**
 * A closing dialog hands a notice from its feedback slot to the deck, under
 * the same id so `update` and `dismiss` still reach it, and it is announced.
 */
export function adoptToast(id: ToastId, options: ToastOptions): void {
  routed.delete(id);
  set(showToast(toastStore.getState(), id, options, now()).state);
  announceToast(options);
}

/** The user dismissed a toast (its close button, Escape, a swipe). */
export function dismissToastByUser(id: ToastId): void {
  const record = toastStore.getState().toasts.find((candidate) => candidate.id === id);
  if (record === undefined || record.closing) return;
  set(dismissToast(toastStore.getState(), id));
  record.options.onDismiss?.();
}

/** The host finished a toast's exit. */
export function finishToastExit(id: ToastId): void {
  set(removeToast(toastStore.getState(), id));
}

export function setToastPause(reason: ToastPauseReason, paused: boolean): void {
  const before = pauseReasons.size > 0;
  if (paused) pauseReasons.add(reason);
  else pauseReasons.delete(reason);
  const after = pauseReasons.size > 0;
  if (before === after) return;
  const state = toastStore.getState();
  set(after ? pauseToasts(state, now()) : resumeToasts(state, now()));
}

// Timers pause while a modal is open.
layerStack.subscribe(() => setToastPause("modal", layerStack.modalDepth() > 0));

/** A dialog registers its feedback slot while it is open; returns the unregistration. */
export function registerModalFeedback(sink: ModalFeedbackSink): () => void {
  const entry = { id: nextId, sink };
  nextId += 1;
  sinks.push(entry);
  return () => {
    const index = sinks.indexOf(entry);
    if (index !== -1) sinks.splice(index, 1);
    for (const [id, owner] of routed) if (owner === sink) routed.delete(id);
  };
}

/** The stage rectangle the toast viewport sits in, in viewport pixels (P2A publishes it). */
export interface ToastAnchor {
  /** Distance from the window's right edge to the stage's end edge. */
  right: number;
  /** Distance from the window's bottom edge to the stage's bottom edge. */
  bottom: number;
  /** The stage's inline size. */
  width: number;
  /** The stage shows a composer: the deck rises above it. */
  composer: boolean;
}

/**
 * Places the toast viewport in the stage's bottom-end corner (custom
 * properties on the toast root, written through CSSOM when the stage
 * resizes, never per frame). `null` returns it to the window's corner.
 */
export function setToastAnchor(anchor: ToastAnchor | null): void {
  const root = getLayerRoots()?.toast;
  if (root === undefined) return;
  if (anchor === null) {
    root.style.removeProperty("--hub-stage-right");
    root.style.removeProperty("--hub-stage-bottom");
    root.style.removeProperty("--hub-stage-width");
    delete root.dataset.hasComposer;
    return;
  }
  root.style.setProperty("--hub-stage-right", `${anchor.right}px`);
  root.style.setProperty("--hub-stage-bottom", `${anchor.bottom}px`);
  root.style.setProperty("--hub-stage-width", `${anchor.width}px`);
  if (anchor.composer) root.dataset.hasComposer = "";
  else delete root.dataset.hasComposer;
}
