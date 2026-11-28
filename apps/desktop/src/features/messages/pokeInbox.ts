// Received pokes: one live listener for every screen, an ephemeral line for five
// seconds, and the window effect. Nothing is persisted.
import { useEffect, useSyncExternalStore } from "react";
import type { UnlistenFn } from "@tauri-apps/api/event";

import { listenForDmPokes, type DmPokeReceived } from "../../bridge/dmPokeBridge";

export const POKE_LINE_MS = 5_000;

export interface ReceivedPoke {
  accountId: string | null;
  peerAccountId: string;
  atMs: number;
  sequence: number;
}

type Effect = (poke: DmPokeReceived) => void;

let state: ReceivedPoke | null = null;
let sequence = 0;
let timer: ReturnType<typeof setTimeout> | null = null;
let watching = 0;
let listening: Promise<UnlistenFn> | null = null;
const subscribers = new Set<() => void>();
const effects = new Set<Effect>();

function notify(): void {
  for (const subscriber of subscribers) subscriber();
}

function onReceived(poke: DmPokeReceived): void {
  if (poke.peerAccountId === null) return;
  sequence += 1;
  state = {
    accountId: poke.accountId,
    peerAccountId: poke.peerAccountId,
    atMs: poke.atMs,
    sequence,
  };
  notify();
  if (timer !== null) clearTimeout(timer);
  const current = sequence;
  timer = setTimeout(() => {
    timer = null;
    if (state?.sequence !== current) return;
    state = null;
    notify();
  }, POKE_LINE_MS);
  for (const effect of effects) effect(poke);
}

function subscribe(listener: () => void): () => void {
  subscribers.add(listener);
  return () => subscribers.delete(listener);
}

function subscribeEffect(effect: Effect): () => void {
  effects.add(effect);
  return () => effects.delete(effect);
}

/** Starts the one listener while any screen watches; the last one stops it. */
export function watchDmPokes(): () => void {
  watching += 1;
  if (listening === null) {
    const started = listenForDmPokes(onReceived);
    listening = started;
    started.catch(() => {
      if (listening === started) listening = null;
    });
  }
  let stopped = false;
  return () => {
    if (stopped) return;
    stopped = true;
    watching -= 1;
    if (watching > 0) return;
    const stopping = listening;
    listening = null;
    state = null;
    sequence = 0;
    if (timer !== null) clearTimeout(timer);
    timer = null;
    notify();
    if (stopping !== null) void stopping.then((stop) => stop(), () => undefined);
  };
}

/** The newest poke of `peerAccountId`, or null once its five seconds pass. */
export function useDmPokeLine(peerAccountId: string): ReceivedPoke | null {
  useEffect(() => watchDmPokes(), []);
  return useSyncExternalStore(
    subscribe,
    () =>
      state !== null && state.peerAccountId === peerAccountId ? state : null,
    () => null,
  );
}

export function subscribeReceivedPokes(effect: Effect): () => void {
  return subscribeEffect(effect);
}

export function receivePokeForTest(poke: DmPokeReceived): void {
  onReceived(poke);
}

export function clearPokesForTest(): void {
  if (timer !== null) clearTimeout(timer);
  timer = null;
  state = null;
  notify();
}
