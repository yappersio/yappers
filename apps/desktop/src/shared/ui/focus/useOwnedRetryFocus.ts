import { useCallback, useLayoutEffect, useRef } from "react";
import { useCurrentSession } from "../../../state/session/currentSession";

interface RetryFocus {
  origin: HTMLElement;
  anchor: HTMLElement | null;
  release(): void;
}

function usable(node: HTMLElement): boolean {
  if (!node.isConnected || node.matches(":disabled, [aria-disabled='true']") ||
    node.closest("[inert], [hidden], [aria-hidden='true']") !== null ||
    node.closest("[data-scope='dialog'][data-status='close'], " +
      "[data-scope='sheet'][data-status='close']") !== null ||
    node.getClientRects().length === 0) return false;
  const visibility = getComputedStyle(node).visibility;
  return visibility !== "hidden" && visibility !== "collapse";
}

/** A focused Retry owns one handoff when its action disappears, never a fresh view's focus. */
export function useOwnedRetryFocus(
  scope: () => HTMLElement | null,
  pending: boolean,
  identity?: unknown,
): (origin: HTMLElement) => void {
  const session = useCurrentSession();
  const owned = useRef<RetryFocus | null>(null);
  const cancel = useCallback(() => {
    owned.current?.release();
    owned.current = null;
  }, []);
  const begin = useCallback((origin: HTMLElement) => {
    cancel();
    if (document.activeElement !== origin) return;
    const ticket: RetryFocus = { origin, anchor: null, release: () => {} };
    const focusAway = (event: FocusEvent) => {
      if (event.target !== ticket.origin && event.target !== ticket.anchor &&
        event.target !== document.body) cancel();
    };
    const pointerAway = (event: PointerEvent) => {
      const node = event.target;
      if (!(node instanceof Node) || (!ticket.origin.contains(node) &&
        !ticket.anchor?.contains(node))) cancel();
    };
    ticket.release = () => {
      document.removeEventListener("focusin", focusAway, true);
      document.removeEventListener("pointerdown", pointerAway, true);
      window.removeEventListener("blur", cancel);
    };
    owned.current = ticket;
    document.addEventListener("focusin", focusAway, true);
    document.addEventListener("pointerdown", pointerAway, true);
    window.addEventListener("blur", cancel);
  }, [cancel]);

  useLayoutEffect(() => cancel, [cancel, identity, session?.epoch]);
  useLayoutEffect(() => {
    const ticket = owned.current;
    if (ticket === null) return;
    const active = document.activeElement;
    if (active !== document.body && active !== ticket.origin && active !== ticket.anchor) {
      cancel();
      return;
    }
    if (ticket.origin.isConnected && active === ticket.origin) {
      if (!pending) cancel();
      return;
    }
    const region = scope();
    if (region === null || !region.isConnected) { cancel(); return; }
    const heading = region.querySelector<HTMLElement>("h1, h2, h3");
    const controls = pending ? [] : [...region.querySelectorAll<HTMLElement>(
      "button, input:not([type='hidden']), textarea, select, a[href], [tabindex='0']",
    )];
    const target = [...controls, heading].find((node): node is HTMLElement =>
      node !== null && usable(node));
    if (target === undefined) { cancel(); return; }
    ticket.anchor = target;
    if (active !== target) target.focus({ preventScroll: true });
    if (!pending) cancel();
  });
  return begin;
}
