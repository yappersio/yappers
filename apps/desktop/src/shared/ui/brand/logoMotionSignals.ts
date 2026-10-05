import { canonicalStore } from "../../../state/canonical/canonicalStore";

export type LogoVisualSignal = { kind: "input" | "notification"; accountId: string | null };
const listeners = new Set<(signal: LogoVisualSignal) => void>();
export function subscribeLogoVisual(listener: (signal: LogoVisualSignal) => void): () => void {
  listeners.add(listener); return () => { listeners.delete(listener); };
}
export function currentLogoAccount(): string | null {
  const load = canonicalStore.getState().loadState;
  return load.kind === "ready" && load.snapshot.account.state === "ready" ? load.snapshot.account.accountId : null;
}
/** Actual composer input only; no text is copied into this visual channel. */
export function logoComposerInput(): void {
  const signal: LogoVisualSignal = { kind: "input", accountId: currentLogoAccount() };
  for (const listener of listeners) listener(signal);
}
/** Called only by an accepted active notification delivery; hidden news never queues a hop. */
export function logoNotification(accountId: string): void {
  if (typeof document === "undefined" || document.hidden || currentLogoAccount() !== accountId) return;
  for (const listener of listeners) listener({ kind: "notification", accountId });
}
