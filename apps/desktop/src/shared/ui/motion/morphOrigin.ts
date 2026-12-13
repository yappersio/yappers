// Dialogs and menus use the last visible control press, including on WebKit
// where a clicked button does not necessarily receive focus.
const PRESSABLE = 'button, [role="button"], a[href], [role="menuitem"], [role="option"], [role="tab"], [role="link"]';
/** A press older than this opened nothing on screen now. */
export const MORPH_PRESS_WINDOW_MS = 1_000;
const KEPT = 6;

interface Press {
  element: Element;
  at: number;
}

const presses: Press[] = [];

function note(target: EventTarget | null): void {
  if (!(target instanceof Element)) return;
  const element = target.closest(PRESSABLE);
  if (element === null) return;
  presses.unshift({ element, at: performance.now() });
  presses.length = Math.min(presses.length, KEPT);
}

/** Records the document's presses until the returned call (the shell, once). */
export function trackMorphPresses(doc: Document): () => void {
  const onPointer = (event: PointerEvent) => note(event.target);
  const onKey = (event: KeyboardEvent) => {
    if (event.key === "Enter" || event.key === " ") note(event.target);
  };
  doc.addEventListener("pointerdown", onPointer, true);
  doc.addEventListener("keydown", onKey, true);
  return () => {
    doc.removeEventListener("pointerdown", onPointer, true);
    doc.removeEventListener("keydown", onKey, true);
    presses.length = 0;
  };
}

function shown(element: Element): boolean {
  if (!element.isConnected || element.closest("[inert], [hidden]") !== null) return false;
  const box = element.getBoundingClientRect();
  return box.width > 0 && box.height > 0;
}

/**
 * The newest control pressed within `windowMs` that `accept` takes and that is still on screen;
 * `windowMs` Infinity reads the newest such press at all (a panel closing back into its button).
 */
export function recentPress(
  accept: (element: Element) => boolean = () => true,
  windowMs = MORPH_PRESS_WINDOW_MS,
): Element | null {
  const now = performance.now();
  for (const press of presses) {
    if (now - press.at > windowMs) break;
    if (accept(press.element) && shown(press.element)) return press.element;
  }
  return null;
}
