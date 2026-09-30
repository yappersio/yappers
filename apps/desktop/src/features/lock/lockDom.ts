// What the lock does to the page (test round 1, T30). The app stays mounted behind a lock (the
// network, the calls and the notifications run on), so the lock hides it instead: `<html>` gets
// `data-app-locked`, which `styles/features/app-lock.css` answers by hiding the app root and every
// layer root, and each of those roots is marked `aria-hidden` so assistive technology reads none
// of it (a few skins show elements whose own `visibility` overrides an ancestor's, which
// `aria-hidden` and the opaque lock layer above cover). The lock screen lives in a root of its
// own, outside all of them.
//
// The functions take the document as a narrow interface, so the tests run them on fakes.

import type { LayerStack } from "../../shared/ui/overlay/layerStack";
import { APP_ROOT_ID, LAYER_ROOT_NAMES, layerRootId } from "../../shared/ui/overlay/useLayerRoot";

export const LOCK_ROOT_ID = "hub-lock-root";
export const APP_LOCKED_ATTRIBUTE = "data-app-locked";

export interface LockNode {
  getAttribute(name: string): string | null;
  setAttribute(name: string, value: string): void;
  removeAttribute(name: string): void;
}

export interface LockDocument {
  documentElement: LockNode;
  getElementById(id: string): LockNode | null;
}

/** The roots that hold the app: its own and every layer root (menus, dialogs, toasts, the live region). */
export function coveredRootIds(): string[] {
  return [APP_ROOT_ID, ...LAYER_ROOT_NAMES.map(layerRootId)];
}

/**
 * Hides the app from sight and from assistive technology; returns the undo, which puts back what
 * each root's `aria-hidden` was.
 */
export function coverApp(doc: LockDocument): () => void {
  doc.documentElement.setAttribute(APP_LOCKED_ATTRIBUTE, "");
  const before: [LockNode, string | null][] = [];
  for (const id of coveredRootIds()) {
    const root = doc.getElementById(id);
    if (root === null) continue;
    before.push([root, root.getAttribute("aria-hidden")]);
    root.setAttribute("aria-hidden", "true");
  }
  return () => {
    doc.documentElement.removeAttribute(APP_LOCKED_ATTRIBUTE);
    for (const [root, value] of before) {
      if (value === null) root.removeAttribute("aria-hidden");
      else root.setAttribute("aria-hidden", value);
    }
  };
}

/**
 * Asks every open layer (dialogs, menus, the command palette, a confirmation) to close, and every
 * layer that opens afterwards -- a deep link's dialog, a late menu -- the moment it does: nothing
 * may stay open behind the lock, where a modal would trap Tab and make the roots inert. A layer
 * with work in flight answers for itself. Returns the stop.
 */
export function closeLayersWhileLocked(stack: Pick<LayerStack, "closeAll" | "subscribe">): () => void {
  let closing = false;
  const close = () => {
    if (closing) return;
    closing = true;
    try {
      stack.closeAll("lock");
    } finally {
      closing = false;
    }
  };
  close();
  return stack.subscribe(close);
}

/**
 * The lock screen's own root, a `<body>` child above every layer root (created on first use).
 * `data-hub-lock-layer` tells the layer stack its keys and presses are not for the layers below.
 */
export function ensureLockRoot(doc: Document): HTMLElement {
  const existing = doc.getElementById(LOCK_ROOT_ID);
  if (existing !== null) return existing;
  const root = doc.createElement("div");
  root.id = LOCK_ROOT_ID;
  root.setAttribute("data-hub-lock-layer", "");
  doc.body.append(root);
  return root;
}
