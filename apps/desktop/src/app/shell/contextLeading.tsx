// The overlay context sheet's header slots: the start of its one header row, before the title,
// and its end, before the close button. The content fills them (a sub-view's Back, the members
// panel's invite), so the overlay reads as one header, as the docked column's content draws its
// own; the shell stays generic. The slots exist only while the overlay sheet shows: without them
// `ContextLeading` draws nothing, and the content heads itself.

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

let trailingHost: HTMLElement | null = null;
const trailingListeners = new Set<() => void>();

/** The overlay header's end slot element, or null (ref callback of the shell's slot). */
export function setContextTrailingHost(element: HTMLElement | null): void {
  if (trailingHost === element) return;
  trailingHost = element;
  for (const listener of trailingListeners) listener();
}

/** The end slot, while the overlay sheet shows it: content draws its header's controls there. */
export function useContextTrailingHost(): HTMLElement | null {
  return useSyncExternalStore(
    (listener) => {
      trailingListeners.add(listener);
      return () => trailingListeners.delete(listener);
    },
    () => trailingHost,
    () => null,
  );
}
