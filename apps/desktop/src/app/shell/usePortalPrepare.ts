// Prepare on intent (design-system 5.3.2 Prepare): every Space link -- the
// switcher's items, Home's Spaces list, the "Select a Space" cards and the
// command palette's highlighted Space row -- prepares its portal on pointer
// intent (the pointer resting 80 ms) or keyboard focus, through this one
// hook. Preparing fetches what the destination scene first needs and asks
// the engine to build the portal's layers hidden; a later travel to the same
// Space reuses them. The pointer leaving before the intent completes
// prepares nothing; nothing stays scheduled after unmount.

import { useCallback, useEffect, useMemo, useRef } from "react";

import { portalEngine } from "../../shared/ui/portal/portalEngine";
import { prefetchSpace, useSpaceTravelRequest } from "./spaceTravel";

/** How long the pointer rests on a link before its portal prepares (a logic timer). */
export const PREPARE_INTENT_MS = 80;

export interface PrepareIntent {
  pointerEnter(): void;
  pointerLeave(): void;
  focus(): void;
  dispose(): void;
}

export interface IntentTimers {
  set(callback: () => void, ms: number): number;
  clear(handle: number): void;
}

const browserTimers: IntentTimers = {
  set: (callback, ms) => window.setTimeout(callback, ms),
  clear: (handle) => window.clearTimeout(handle),
};

/** The intent logic of one link (pure apart from `timers`; exported for tests). */
export function createPrepareIntent(prepare: () => void, timers: IntentTimers = browserTimers): PrepareIntent {
  let pending: number | null = null;
  const cancel = () => {
    if (pending === null) return;
    timers.clear(pending);
    pending = null;
  };
  return {
    pointerEnter() {
      cancel();
      pending = timers.set(() => {
        pending = null;
        prepare();
      }, PREPARE_INTENT_MS);
    },
    pointerLeave: cancel,
    focus() {
      cancel();
      prepare();
    },
    dispose: cancel,
  };
}

/**
 * Prepares the portal to a Space now (the palette's highlighted row, idle
 * preparation). `origin` is the rectangle the travel will start from (the
 * item a pointer or focus rests on), so the prepared portal is the one that
 * plays and is reused, not rebuilt.
 */
export function usePrepareSpace(): (spaceId: string, origin?: DOMRect) => void {
  const build = useSpaceTravelRequest();
  return useCallback(
    (spaceId: string, origin?: DOMRect) => {
      const req = build({ spaceId, origin }, "space");
      if (req === null) return;
      prefetchSpace(spaceId);
      portalEngine.prepare(req);
    },
    [build],
  );
}

export interface PortalPrepareBindings {
  onPointerEnter(event: { currentTarget: Element }): void;
  onPointerLeave(): void;
  onFocus(event: { currentTarget: Element }): void;
}

/**
 * Bindings for one Space link: spread them on the element that travels (its
 * rectangle is the prepared portal's origin).
 */
export function usePortalPrepare(spaceId: string): PortalPrepareBindings {
  const prepareSpace = usePrepareSpace();
  const target = useRef<Element | null>(null);
  const latest = useRef({ prepareSpace, spaceId });
  latest.current = { prepareSpace, spaceId };
  const intent = useMemo(
    () =>
      createPrepareIntent(() =>
        latest.current.prepareSpace(latest.current.spaceId, target.current?.getBoundingClientRect()),
      ),
    [],
  );
  useEffect(() => () => intent.dispose(), [intent]);
  return useMemo(
    () => ({
      onPointerEnter(event) {
        target.current = event.currentTarget;
        intent.pointerEnter();
      },
      onPointerLeave: intent.pointerLeave,
      onFocus(event) {
        target.current = event.currentTarget;
        intent.focus();
      },
    }),
    [intent],
  );
}
