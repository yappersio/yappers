// The sender's own 30-second per-friend poke cooldown. The receiver has its own
// limit; this one keeps a normal client from ever reaching it. One timer serves
// every mounted conversation and is cleared with the last subscriber.
import { useSyncExternalStore } from "react";

export const POKE_COOLDOWN_MS = 30_000;

const ends = new Map<string, number>();
const listeners = new Set<() => void>();
let timer: ReturnType<typeof setTimeout> | null = null;

export function pokeCooldownKey(accountId: string, peerAccountId: string): string {
  return `${accountId}:${peerAccountId}`;
}

export function pokeCooldownRemainingMs(
  key: string,
  now = performance.now(),
): number {
  return Math.max(0, (ends.get(key) ?? 0) - now);
}

function notify(): void {
  for (const listener of listeners) listener();
}

function prune(now: number): void {
  for (const [key, end] of ends) if (end <= now) ends.delete(key);
}

function schedule(): void {
  if (timer !== null) clearTimeout(timer);
  timer = null;
  if (listeners.size === 0) return;
  const now = performance.now();
  prune(now);
  let next = Number.POSITIVE_INFINITY;
  for (const end of ends.values()) next = Math.min(next, end);
  if (!Number.isFinite(next)) return;
  timer = setTimeout(() => {
    timer = null;
    notify();
    schedule();
  }, Math.max(1, next - now));
}

export function startPokeCooldown(
  key: string,
  now = performance.now(),
  duration = POKE_COOLDOWN_MS,
): void {
  ends.set(key, now + duration);
  notify();
  schedule();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  schedule();
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) {
      if (timer !== null) clearTimeout(timer);
      timer = null;
    }
  };
}

export function usePokeCooldown(key: string): number {
  return useSyncExternalStore(
    subscribe,
    () => pokeCooldownRemainingMs(key),
    () => 0,
  );
}

export function subscribePokeCooldownForTest(listener: () => void): () => void {
  return subscribe(listener);
}

export function pokeCooldownTimerActiveForTest(): boolean {
  return timer !== null;
}

export function clearPokeCooldownsForTest(): void {
  ends.clear();
  if (timer !== null) clearTimeout(timer);
  timer = null;
  notify();
}
