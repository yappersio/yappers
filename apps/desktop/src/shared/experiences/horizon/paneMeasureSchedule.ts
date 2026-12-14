import type { PortalPhase } from "../../ui/portal/types";

/** These phases hold non-resting portal poses. Preparing and Settle have no displaced layout to cache. */
export function portalPoseHeld(phase: PortalPhase): boolean {
  return phase === "cover" || phase === "hold" || phase === "reveal";
}

/** Coalesce a burst of observations outside the animation clock. Portal
 * phase changes request a fresh measurement once the surfaces are at rest. */
export function createPaneMeasureSchedule(dependencies: {
  blocked(): boolean;
  enqueue(callback: () => void): void;
  measure(): void;
}) {
  let queued = false, disposed = false;
  // Browser scheduling functions such as queueMicrotask require a Window
  // receiver or a bare call. The dependency bag is not a Window.
  const { enqueue } = dependencies;
  function request() {
    if (disposed || queued || dependencies.blocked()) return;
    queued = true;
    enqueue(() => {
      queued = false;
      if (!disposed && !dependencies.blocked()) dependencies.measure();
    });
  }
  return { request, dispose() { disposed = true; } };
}
