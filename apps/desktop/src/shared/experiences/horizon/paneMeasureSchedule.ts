import type { PortalPhase } from "../../ui/portal/types";

/** These phases hold non-resting portal poses. Preparing and Settle have no displaced layout to cache. */
export function portalPoseHeld(phase: PortalPhase): boolean {
  return phase === "cover" || phase === "hold" || phase === "reveal";
}

/** Coalesce observer delivery, retaining a dirty request until the portal releases its posed surfaces. */
export function createPaneMeasureSchedule(dependencies: {
  blocked(): boolean;
  frame(callback: () => void): number;
  cancelFrame(id: number): void;
  measure(): void;
}) {
  let frame: number | null = null;
  let generation = 0, dirty = false, disposed = false;
  function cancel() {
    generation += 1;
    if (frame !== null) dependencies.cancelFrame(frame);
    frame = null;
  }
  function request() {
    if (disposed) return;
    dirty = true;
    if (dependencies.blocked()) { cancel(); return; }
    if (frame !== null) return;
    const owner = ++generation;
    frame = dependencies.frame(() => {
      if (disposed || owner !== generation) return;
      frame = null;
      if (dependencies.blocked() || !dirty) return;
      dirty = false;
      dependencies.measure();
    });
  }
  return { request, dispose() { if (disposed) return; disposed = true; dirty = false; cancel(); } };
}
