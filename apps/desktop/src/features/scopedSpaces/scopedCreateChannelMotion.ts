// Commit the channel layout once. Only the app picker's opacity changes over time.
import { useEffect, useRef, useState } from "react";

import type { ScopedChannelKind } from "./scopedCreateChannelFlow";

export type AppPickerPhase = "entering" | "visible" | "leaving" | "gone";

/** The picker fades in once the layout is ready. */
export const APP_PICKER_ENTER_DELAY_MS = 80;
/** The picker fades out, then the size collapses. */
export const APP_PICKER_EXIT_MS = 140;

export function reducedMotionEnabled(datasetValue: string | undefined, mediaMatches: boolean): boolean {
  return datasetValue === "reduced" || mediaMatches;
}

export function preferredReducedMotion(): boolean {
  if (typeof document === "undefined") return false;
  return reducedMotionEnabled(
    document.documentElement.dataset.hubMotion,
    typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches,
  );
}

/** What an app room's picker shows on its first paint: visible when the dialog opens there. */
export function initialAppPickerPhase(kind: ScopedChannelKind, canInstall: boolean): AppPickerPhase {
  return kind === "app" && canInstall ? "visible" : "gone";
}

export interface AppPickerPhaseStep {
  phase: AppPickerPhase;
  /** Wait this long before the phase settles to visible/gone. */
  delayMs: number;
}

/**
 * The next phase for one type change. Entering waits for the size change to start; leaving
 * keeps the picker mounted for its fade before the size collapses. Reduced motion skips both.
 */
export function appPickerPhaseStep(
  current: AppPickerPhase,
  kind: ScopedChannelKind,
  canInstall: boolean,
  reduced: boolean,
): AppPickerPhaseStep {
  if (!canInstall) return { phase: "gone", delayMs: 0 };
  if (kind === "app") {
    if (reduced || current === "visible") return { phase: "visible", delayMs: 0 };
    return { phase: "entering", delayMs: APP_PICKER_ENTER_DELAY_MS };
  }
  if (reduced || current === "gone") return { phase: "gone", delayMs: 0 };
  return { phase: "leaving", delayMs: APP_PICKER_EXIT_MS };
}

/** The phase as this render should show it; reduced motion never holds a fade. */
export function effectiveAppPickerPhase(
  phase: AppPickerPhase,
  kind: ScopedChannelKind,
  canInstall: boolean,
  reduced: boolean,
): AppPickerPhase {
  if (!canInstall) return "gone";
  if (reduced) return kind === "app" ? "visible" : "gone";
  return phase;
}

export function useAppPickerPhase(kind: ScopedChannelKind, canInstall: boolean): AppPickerPhase {
  const [phase, setPhase] = useState<AppPickerPhase>(() => initialAppPickerPhase(kind, canInstall));
  const current = useRef(phase);
  current.current = phase;

  useEffect(() => {
    const reduced = preferredReducedMotion();
    const step = appPickerPhaseStep(current.current, kind, canInstall, reduced);
    if (step.delayMs === 0) {
      setPhase(step.phase);
      return;
    }
    setPhase(step.phase);
    const timer = setTimeout(() => setPhase(kind === "app" ? "visible" : "gone"), step.delayMs);
    return () => clearTimeout(timer);
  }, [canInstall, kind]);

  return effectiveAppPickerPhase(phase, kind, canInstall, preferredReducedMotion());
}
