import {
  createContext,
  useCallback,
  useContext,
  useLayoutEffect,
  useMemo,
  useRef,
  type CSSProperties,
} from "react";

import {
  sameMessagesAppearanceTarget,
  type AppearanceBackground,
  type AppearanceConfig,
  type AppearanceOverrides,
  type MessagesAppearanceTarget,
} from "../../../state/layout/appearanceSchema";
import { resolveAppearance } from "./appearanceResolver";

/** The CSS variables one appearance sets on its surface (the same names the preview writes). */
function appearanceVariables(appearance: AppearanceConfig): Record<string, string> {
  return {
    "--messages-surface-opacity-percent": `${appearance.surfaceOpacity * 100}%`,
    "--messages-frame-strength-percent": `${appearance.frameStrength * 100}%`,
    "--messages-panel-radius": `${appearance.panelRadius}px`,
    "--messages-bubble-radius": `${appearance.bubbleRadius}px`,
  };
}

export function appearancePresentation(appearance: AppearanceConfig): {
  style: CSSProperties;
  material: AppearanceConfig["material"];
  background: string;
  frameTint: AppearanceConfig["frameTint"];
  incomingSurface: AppearanceConfig["incomingBubbleSurface"];
  outgoingSurface: AppearanceConfig["outgoingBubbleSurface"];
} {
  return {
    style: appearanceVariables(appearance) as CSSProperties,
    material: appearance.material,
    background:
      appearance.background.kind === "safe-color"
        ? appearance.background.token
        : appearance.background.kind,
    frameTint: appearance.frameTint,
    incomingSurface: appearance.incomingBubbleSurface,
    outgoingSurface: appearance.outgoingBubbleSurface,
  };
}

/** The attributes a view's surface carries for its appearance. */
export function appearanceAttributes(appearance: AppearanceConfig) {
  const presentation = appearancePresentation(appearance);
  return {
    style: presentation.style,
    "data-appearance-material": presentation.material,
    "data-appearance-background": presentation.background,
    "data-appearance-frame-tint": presentation.frameTint,
    "data-appearance-incoming": presentation.incomingSurface,
    "data-appearance-outgoing": presentation.outgoingSurface,
  };
}

// ---------------------------------------------------------------------------
// The live preview (design-system 10.9, finding P-08): while a slider moves,
// the inspector writes CSS variables straight onto the surfaces showing the
// previewed layer, at most once per frame, and commits to the layout store
// only on release. No React render runs per input. Discrete choices
// (selects) commit at once and render normally.

/** Which layer a surface shows: the classic view, a Canvas, or one panel of it (with its own overrides). */
export type AppearanceSurfaceScope =
  | { scope: "classic"; accountId: string }
  | { scope: "canvas"; accountId: string; canvasId: string }
  | {
      scope: "panel";
      accountId: string;
      canvasId: string;
      panelId: string;
      overrides: AppearanceOverrides;
    };

/** A managed background's preview hooks (`ManagedBackgroundLayer`). */
export interface BackgroundPreviewHandle {
  /** The inspector opened on this surface: bake the Blur slider's four levels. */
  prepare(): void;
  /** Shows `background` (position, dim, blur) without a render. */
  preview(background: AppearanceBackground): void;
  /** A preview settled on a commit: show the committed background again (the Blur levels stay). */
  restore(): void;
  /** The inspector closed: show the committed background and let the Blur levels go. */
  release(): void;
}

interface SurfaceEntry {
  element: HTMLElement;
  scope: AppearanceSurfaceScope;
  committed: AppearanceConfig;
  background: BackgroundPreviewHandle | null;
}

const surfaces = new Set<SurfaceEntry>();

/**
 * What a surface shows while `target` previews `appearance` (with the
 * readability guard applied, as the committed path does), or null when the
 * preview does not reach it.
 */
function derivedAppearance(
  entry: SurfaceEntry,
  target: MessagesAppearanceTarget,
  appearance: AppearanceConfig,
): AppearanceConfig | null {
  const scope = entry.scope;
  if (scope.accountId !== target.accountId) return null;
  switch (target.scope) {
    case "defaults":
      return null;
    case "classic":
      return scope.scope === "classic" ? resolveAppearance(appearance) : null;
    case "canvas":
      if (scope.scope === "canvas" && scope.canvasId === target.canvasId) {
        return resolveAppearance(appearance);
      }
      if (scope.scope === "panel" && scope.canvasId === target.canvasId) {
        return resolveAppearance(appearance, scope.overrides);
      }
      return null;
    case "panel":
      return scope.scope === "panel" &&
        scope.canvasId === target.canvasId &&
        scope.panelId === target.panelId
        ? resolveAppearance(appearance)
        : null;
  }
}

function writeSurface(entry: SurfaceEntry, appearance: AppearanceConfig) {
  for (const [name, value] of Object.entries(appearanceVariables(appearance))) {
    entry.element.style.setProperty(name, value);
  }
  entry.background?.preview(appearance.background);
}

let pending: { target: MessagesAppearanceTarget; appearance: AppearanceConfig } | null = null;
let frame: number | null = null;

function flush() {
  frame = null;
  const next = pending;
  pending = null;
  if (next === null) return;
  for (const entry of surfaces) {
    const appearance = derivedAppearance(entry, next.target, next.appearance);
    if (appearance !== null) writeSurface(entry, appearance);
  }
}

/** Targets an open inspector previews: a background that appears on one of their surfaces prepares at once. */
const previewTargets = new Set<MessagesAppearanceTarget>();

function previewReaches(entry: SurfaceEntry): boolean {
  for (const target of previewTargets) {
    if (derivedAppearance(entry, target, entry.committed) !== null) return true;
  }
  return false;
}

/** The inspector opened on `target` (or its surface gained an image): its surfaces get ready (the Blur levels bake). */
export function beginAppearancePreview(target: MessagesAppearanceTarget): void {
  previewTargets.add(target);
  for (const entry of surfaces) {
    if (derivedAppearance(entry, target, entry.committed) !== null) {
      entry.background?.prepare();
    }
  }
}

/** Shows `appearance` on every surface of `target`, batched to the next frame (the newest input wins). */
export function previewAppearanceLive(
  target: MessagesAppearanceTarget,
  appearance: AppearanceConfig,
): void {
  pending = { target, appearance };
  if (frame === null) frame = window.requestAnimationFrame(flush);
}

function dropPending(target: MessagesAppearanceTarget) {
  if (pending === null || !sameMessagesAppearanceTarget(pending.target, target)) return;
  pending = null;
  if (frame !== null) {
    window.cancelAnimationFrame(frame);
    frame = null;
  }
}

/**
 * A preview of `target` was committed: once the view has rendered the
 * committed layer (the next frame), each of its surfaces shows it again,
 * so an Undo or a later commit is never hidden behind a stale preview. The
 * inspector stays open: the Blur levels are kept. A new gesture started
 * meanwhile keeps its preview.
 */
export function settleAppearancePreview(target: MessagesAppearanceTarget): void {
  window.requestAnimationFrame(() => {
    if (pending !== null && sameMessagesAppearanceTarget(pending.target, target)) return;
    for (const entry of surfaces) {
      if (derivedAppearance(entry, target, entry.committed) === null) continue;
      writeSurface(entry, entry.committed);
      entry.background?.restore();
    }
  });
}

/** The inspector on `target` closed: drops a pending preview and shows each surface as committed again. */
export function endAppearancePreview(target: MessagesAppearanceTarget): void {
  dropPending(target);
  for (const open of previewTargets) {
    if (sameMessagesAppearanceTarget(open, target)) previewTargets.delete(open);
  }
  for (const entry of surfaces) {
    if (derivedAppearance(entry, target, entry.committed) === null) continue;
    writeSurface(entry, entry.committed);
    entry.background?.release();
  }
}

interface SurfaceContextValue {
  setBackground(handle: BackgroundPreviewHandle | null): void;
}

const AppearanceSurfaceContext = createContext<SurfaceContextValue | null>(null);

export const AppearanceSurfaceProvider = AppearanceSurfaceContext.Provider;

/**
 * Registers a view's surface for the live preview: returns the ref for its
 * element and the context value its `ManagedBackgroundLayer` registers
 * through. `committed` is what the surface renders now.
 */
export function useAppearanceSurface(
  scope: AppearanceSurfaceScope,
  committed: AppearanceConfig,
): { ref(element: HTMLElement | null): void; context: SurfaceContextValue } {
  const entry = useRef<SurfaceEntry | null>(null);
  const background = useRef<BackgroundPreviewHandle | null>(null);
  const latest = useRef({ scope, committed });
  latest.current = { scope, committed };

  useLayoutEffect(() => {
    if (entry.current === null) return;
    entry.current.scope = scope;
    entry.current.committed = committed;
  });

  const ref = useCallback((element: HTMLElement | null) => {
    if (entry.current !== null) {
      surfaces.delete(entry.current);
      entry.current = null;
    }
    if (element === null) return;
    entry.current = {
      element,
      scope: latest.current.scope,
      committed: latest.current.committed,
      background: background.current,
    };
    surfaces.add(entry.current);
  }, []);

  const context = useMemo<SurfaceContextValue>(
    () => ({
      setBackground(handle) {
        background.current = handle;
        if (entry.current === null) return;
        entry.current.background = handle;
        if (handle !== null && previewReaches(entry.current)) handle.prepare();
      },
    }),
    [],
  );

  return { ref, context };
}

/** For `ManagedBackgroundLayer`: registers its preview hooks with the surface around it. */
export function useBackgroundPreviewRegistration(handle: BackgroundPreviewHandle): void {
  const surface = useContext(AppearanceSurfaceContext);
  useLayoutEffect(() => {
    if (surface === null) return undefined;
    surface.setBackground(handle);
    return () => surface.setBackground(null);
  }, [handle, surface]);
}
