import type { LayerStack } from "../../shared/ui/overlay/layerStack";

export interface ContextInertRestore {
  attach(element: HTMLElement | null): void;
  dispose(): void;
}

/** A visible context host can retain native inherited inertness after modal restoration and adoption. */
export function createContextInertRestore(
  stack: Pick<LayerStack, "modalDepth" | "subscribe">,
  frames = {
    request: (callback: FrameRequestCallback) => requestAnimationFrame(callback),
    cancel: (frame: number) => cancelAnimationFrame(frame),
  },
): ContextInertRestore {
  let element: HTMLElement | null = null;
  let modalSeen = stack.modalDepth() > 0;
  let frame: number | null = null;
  let alive = true;

  function cancel() {
    if (frame !== null) frames.cancel(frame);
    frame = null;
  }

  function visible(owner: HTMLElement): boolean {
    return owner.isConnected && !owner.inert && owner.closest("[inert], [hidden]") === null &&
      (typeof owner.checkVisibility === "function"
        ? owner.checkVisibility({ visibilityProperty: true, contentVisibilityAuto: true })
        : owner.getClientRects().length > 0);
  }

  function schedule() {
    cancel();
    if (!alive || !modalSeen || element === null || stack.modalDepth() !== 0) return;
    const owner = element;
    frame = frames.request(() => {
      frame = null;
      if (!alive || owner !== element || !modalSeen || stack.modalDepth() !== 0 || !visible(owner)) return;
      modalSeen = false;
      const active = owner.ownerDocument.activeElement;
      const focused = active instanceof HTMLElement && owner.contains(active) ? active : null;
      // A local false→true→false transition refreshes the browser's cached flat-tree
      // inert state. Never pulse an active modal, a hidden Activity, or another inert scope.
      owner.inert = true;
      owner.inert = false;
      if (focused !== null && visible(focused)) focused.focus({ preventScroll: true });
    });
  }

  const unsubscribe = stack.subscribe(() => {
    if (stack.modalDepth() > 0) {
      modalSeen = true;
      cancel();
    } else schedule();
  });

  return {
    attach(next) { element = next; schedule(); },
    dispose() { alive = false; element = null; cancel(); unsubscribe(); },
  };
}
