// The overlay context sheet's leading slot: the start of its one header row, before the title.
// The content fills it (a sub-view's Back), so the overlay reads as one header, as the docked
// column's content draws its own; the shell stays generic. The slot exists only while the overlay
// sheet shows: without it `ContextLeading` draws nothing, and the content heads itself.

import { useSyncExternalStore, type ReactNode } from "react";
import { createPortal } from "react-dom";

let host: HTMLElement | null = null;
const listeners = new Set<() => void>();

/** The overlay header's slot element, or null (ref callback of the shell's slot). */
export function setContextLeadingHost(element: HTMLElement | null): void {
  if (host === element) return;
  host = element;
  for (const listener of listeners) listener();
}

export function contextLeadingHost(): HTMLElement | null {
  return host;
}

export function subscribeContextLeadingHost(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** The slot, while the overlay sheet shows it. */
export function useContextLeadingHost(): HTMLElement | null {
  return useSyncExternalStore(subscribeContextLeadingHost, contextLeadingHost, () => null);
}

/** Draws `children` at the start of the overlay sheet's header; nothing elsewhere. */
export function ContextLeading({ children }: { children: ReactNode }) {
  const slot = useContextLeadingHost();
  return slot === null ? null : createPortal(children, slot);
}
