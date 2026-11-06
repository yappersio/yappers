// The Twemoji drawings. The pinned collection (10 MB of JSON) is parsed in a worker that keeps it
// and answers lookups by hexcode in batches, so the main thread only ever holds the drawings it
// shows. The worker ends after a quiet minute; a later lookup starts a fresh one.

import { useEffect } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import type { EmojiDataWorker, EmojiWorkerResult } from "./emojiDataWorker";
import { normalizedEmojiHex } from "./emojiUnicode";

export interface EmojiGraphic { body: string; width: number; height: number }
/** A batch's answer: each asked hexcode with its drawing, or null when Twemoji has none. */
export type EmojiGraphicsAnswer = readonly (readonly [string, EmojiGraphic | null])[];
export type EmojiGraphicsWorker = EmojiDataWorker & Pick<Worker, "postMessage">;

type Phase = "idle" | "loading" | "ready" | "failed";
interface GraphicsState {
  /** The worker's dataset: never asked, building, answering, or its last attempt failed. */
  phase: Phase;
  /** Every hexcode answered so far. */
  graphics: ReadonlyMap<string, EmojiGraphic | null>;
}

/** A worker idle this long ends (its parsed collection is the bulk of its memory). */
export const EMOJI_WORKER_IDLE_MS = 60_000;

export function createEmojiGraphicsCache(open: () => EmojiGraphicsWorker,
  { idleMs = EMOJI_WORKER_IDLE_MS, timeoutMs = 30_000 } = {}) {
  const store = createStore<GraphicsState>(() => ({ phase: "idle", graphics: new Map() }));
  let worker: EmojiGraphicsWorker | null = null;
  /** Asked and not sent yet; sent and unanswered; dropped by a failure until the next retry. */
  const queued = new Set<string>();
  let sent: readonly string[] | null = null;
  const missed = new Set<string>();
  let waiters: { resolve(): void; reject(error: unknown): void }[] = [];
  let flushQueued = false;
  let timeout: ReturnType<typeof setTimeout> | undefined;
  let idle: ReturnType<typeof setTimeout> | undefined;

  function close() {
    clearTimeout(timeout);
    clearTimeout(idle);
    if (worker === null) return;
    worker.onmessage = null;
    worker.onerror = null;
    worker.onmessageerror = null;
    worker.terminate();
    worker = null;
  }
  function settle(error: unknown) {
    const held = waiters;
    waiters = [];
    for (const waiter of held) if (error === null) waiter.resolve(); else waiter.reject(error);
  }
  function fail(error: unknown) {
    close();
    for (const hex of [...(sent ?? []), ...queued]) missed.add(hex);
    sent = null;
    queued.clear();
    store.setState({ phase: "failed" });
    settle(error);
  }
  function answer(result: EmojiWorkerResult<EmojiGraphicsAnswer>) {
    clearTimeout(timeout);
    if (!result.ok) { fail(new Error(result.error)); return; }
    sent = null;
    const graphics = new Map(store.getState().graphics);
    for (const [hex, graphic] of result.value) graphics.set(hex, graphic);
    store.setState({ phase: "ready", graphics });
    settle(null);
    if (queued.size > 0) flush();
    else idle = setTimeout(close, idleMs);
  }
  function flush() {
    flushQueued = false;
    if (sent !== null) return;
    clearTimeout(idle);
    try {
      if (worker === null) {
        worker = open();
        worker.onmessage = (event: MessageEvent<EmojiWorkerResult<EmojiGraphicsAnswer>>) => answer(event.data);
        worker.onerror = (event) => {
          event.preventDefault();
          fail(new Error(event.message || "emoji_data_worker_unavailable"));
        };
        worker.onmessageerror = () => fail(new Error("emoji_data_worker_message_unavailable"));
      }
      sent = [...queued];
      queued.clear();
      if (store.getState().phase !== "ready") store.setState({ phase: "loading" });
      timeout = setTimeout(() => fail(new Error("emoji_data_worker_timeout")), timeoutMs);
      worker.postMessage(sent);
    } catch (error) {
      fail(error);
    }
  }
  function schedule() {
    if (flushQueued || sent !== null) return;
    flushQueued = true;
    queueMicrotask(flush);
  }

  /** Asks for one drawing; a glyph re-renders when it is answered. Nothing is asked after a failure. */
  function lookup(hex: string) {
    if (store.getState().graphics.has(hex) || queued.has(hex) || sent?.includes(hex) === true) return;
    if (store.getState().phase === "failed") { missed.add(hex); return; }
    queued.add(hex);
    schedule();
  }

  /** Brings the dataset up (an explicit retry after a failure asks again for what it dropped). */
  function load(): Promise<void> {
    if (store.getState().phase === "failed") {
      for (const hex of missed) queued.add(hex);
      missed.clear();
      store.setState({ phase: "loading" });
    }
    if (store.getState().phase === "ready" && sent === null && queued.size === 0) return Promise.resolve();
    const done = new Promise<void>((resolve, reject) => waiters.push({ resolve, reject }));
    // An empty batch still builds the dataset: the worker answers it once it can answer anything.
    if (sent === null) schedule();
    return done;
  }

  return { store, lookup, load };
}

const cache = createEmojiGraphicsCache(() =>
  new Worker(new URL("./emojiGraphics.worker.ts", import.meta.url), { type: "module" }));
export const emojiGraphicsStore = cache.store;
export const loadEmojiGraphics = cache.load;

export function useEmojiGraphic(char: string): { phase: Phase; graphic: EmojiGraphic | null } {
  const hex = char === "" ? "" : normalizedEmojiHex(char);
  const graphic = useStore(emojiGraphicsStore, (state) => (hex === "" ? undefined : state.graphics.get(hex)));
  const phase = useStore(emojiGraphicsStore, (state) => state.phase);
  useEffect(() => {
    if (hex !== "") cache.lookup(hex);
  }, [hex]);
  if (hex === "") return { phase, graphic: null };
  if (graphic !== undefined) return { phase: "ready", graphic };
  return { phase: phase === "failed" ? "failed" : "loading", graphic: null };
}

/** Isolated tone/hair components have no Twemoji drawing; their labelled controls use swatches. */
export function emojiComponentSwatch(char: string): string | null {
  switch (normalizedEmojiHex(char)) {
    case "1F3FB": return "#f7dece";
    case "1F3FC": return "#f3d2a2";
    case "1F3FD": return "#d5ab88";
    case "1F3FE": return "#af7e57";
    case "1F3FF": return "#7c533e";
    case "1F9B0": return "#d35f2b";
    case "1F9B1": return "#704b36";
    case "1F9B2": return "#e5bb98";
    case "1F9B3": return "#e6e7e8";
    default: return null;
  }
}
