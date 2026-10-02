// The context column's content may take one Escape step of its own before the column closes: a
// sub-view (the shared-content panel) goes back to the column's default view first, as its Back
// button does. The newest registered step answers; an unregistered or declining one leaves the
// key to the column (the overlay sheet closes, the docked column lets it travel on).

import { useLayoutEffect, useRef } from "react";

const steps: Array<() => boolean> = [];

/** Registers `step` as the newest; returns its removal. */
export function registerContextEscape(step: () => boolean): () => void {
  steps.push(step);
  return () => {
    const index = steps.lastIndexOf(step);
    if (index >= 0) steps.splice(index, 1);
  };
}

/** Runs the newest step: whether it handled the key. */
export function runContextEscape(): boolean {
  return steps.at(-1)?.() ?? false;
}

/** While mounted, Escape in the context column runs `step` first (its latest render's). */
export function useContextEscape(step: () => boolean): void {
  const latest = useRef(step);
  latest.current = step;
  useLayoutEffect(() => registerContextEscape(() => latest.current()), []);
}
