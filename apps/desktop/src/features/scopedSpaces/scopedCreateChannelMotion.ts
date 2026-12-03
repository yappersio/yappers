// The create-channel dialog's type-change motion (2026-11-29): the dialog keeps its own width
// and measures the fields' block size so a type change grows or shrinks once, instead of a jump.
// The app picker fades in after the size starts changing, and fades out before the size collapses.
// Everything is instant under reduced motion. Pure phase decisions sit beside the two hooks so
// the timing is testable without a DOM.

import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";

import type { ScopedChannelKind } from "./scopedCreateChannelFlow";

export type AppPickerPhase = "entering" | "visible" | "leaving" | "gone";

/** The size starts changing, then the picker fades in. */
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

function cssMilliseconds(value: string): number | null {
  const number = Number.parseFloat(value);
  if (!Number.isFinite(number)) return null;
  return value.trim().endsWith("ms") ? number : number * 1_000;
}

/** The look's own control and utility durations, halfway between them (~180-240 ms). */
export function resizeDurationMs(control: string, utility: string): number {
  const fast = cssMilliseconds(control);
  const slow = cssMilliseconds(utility);
  if (fast === null && slow === null) return 200;
  if (fast === null) return slow ?? 200;
  if (slow === null) return fast;
  return Math.round((fast + slow) / 2);
}

/**
 * Animates the fields wrapper from its previous block size to its new one. The layout effect
 * catches a type or phase change before the frame paints, so the new content never flashes at
 * its natural height; a ResizeObserver catches the picker lists arriving later. A dialog type
 * change is a measured subtree (design-system 5.1 layout rule). Height is non-compositor; the
 * motion audit allows this one measured case.
 */
export function useSmoothBlockSize(
  ref: RefObject<HTMLElement | null>,
  contentRef: RefObject<HTMLElement | null>,
  revision: unknown,
): void {
  const last = useRef<number | null>(null);
  const running = useRef<Animation | null>(null);

  const animateTo = (node: HTMLElement, before: number, next: number) => {
    if (preferredReducedMotion() || Math.abs(next - before) < 0.5) return;
    const style = getComputedStyle(node);
    const duration = resizeDurationMs(
      style.getPropertyValue("--hub-motion-control"),
      style.getPropertyValue("--hub-motion-utility"),
    );
    if (duration <= 0) return;
    const easing = style.getPropertyValue("--hub-ease-settle").trim() || "ease-out";
    node.style.overflow = "clip";
    // Pin the old size before the animation's first frame, so async observers never paint the
    // new natural height for one frame before the tween starts.
    node.style.height = `${before}px`;
    const animation = node.animate(
      [{ height: `${before}px` }, { height: `${next}px` }],
      { duration, easing },
    );
    running.current = animation;
    void animation.finished.catch(() => {}).finally(() => {
      if (running.current !== animation) return;
      running.current = null;
      node.style.height = "";
      node.style.overflow = "";
    });
  };

  // A type or phase change: measure and start the animation before the next paint.
  useLayoutEffect(() => {
    const node = ref.current;
    const content = contentRef.current;
    if (node === null || content === null) return;
    running.current?.cancel();
    running.current = null;
    node.style.height = "";
    node.style.overflow = "";
    const next = content.getBoundingClientRect().height;
    const before = last.current;
    last.current = next;
    if (before !== null) animateTo(node, before, next);
  }, [contentRef, ref, revision]);

  // Lists that arrive after the type change: the inner content is observed, never the wrapper
  // whose height we animate, so changing the wrapper cannot loop the observer.
  useLayoutEffect(() => {
    const node = ref.current;
    const content = contentRef.current;
    if (node === null || content === null || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      if (running.current !== null) return;
      const next = content.getBoundingClientRect().height;
      const before = last.current;
      last.current = next;
      if (before !== null) animateTo(node, before, next);
    });
    observer.observe(content);
    return () => {
      observer.disconnect();
      running.current?.cancel();
      running.current = null;
      node.style.height = "";
      node.style.overflow = "";
    };
  }, [contentRef, ref]);
}
