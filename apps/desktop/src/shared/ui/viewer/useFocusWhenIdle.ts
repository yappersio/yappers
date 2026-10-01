import { useEffect, type RefObject } from "react";

/**
 * Moves focus to `target` when its view appears, unless the user has already gone somewhere: while
 * focus still rests on the page or on the dialog's own surface (where the dialog put it on
 * opening), the view takes it, so the keys of a picture, a player or a scrolling text work at once.
 */
export function useFocusWhenIdle(target: RefObject<HTMLElement | null>, enabled = true): void {
  useEffect(() => {
    if (!enabled) return;
    const active = document.activeElement;
    const idle =
      active === null ||
      active === document.body ||
      active.matches('[data-scope="dialog"][data-part="content"]');
    if (idle) target.current?.focus({ preventScroll: true });
  }, [target, enabled]);
}
