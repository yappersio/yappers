// Layer roots (design-system 7.1): persistent `<body>` children, one per
// layer, created by `mountDesktopApp` before the first render. Every portal
// resolves its container here, so a menu opened inside a dialog portals into
// that dialog's modal root and stacks above it by local order (scrim 0,
// content 1, floating 2, tooltip 3). Components never use a raw z-index: the
// roots take their z tokens from `styles/components/overlays.css`.

import { createContext, useContext } from "react";

/** Every layer root below the app root, in document order. */
export type LayerRootName =
  | "sheet"
  | "floating"
  | "toast"
  | "drag"
  | "tooltip"
  | "modal-1"
  | "modal-2"
  | "transition"
  | "texture"
  | "announce";

/**
 * The roots in the order of design-system 7.1, after `#root` (the app), then
 * `announce`: the app's one live region (design-system 6.45), in a root the
 * layer stack never makes inert, so announcements made while a dialog is
 * open still reach assistive technology.
 */
export const LAYER_ROOT_NAMES: readonly LayerRootName[] = [
  "sheet",
  "floating",
  "toast",
  "drag",
  "tooltip",
  "modal-1",
  "modal-2",
  "transition",
  "texture",
  "announce",
];

/** The id of the app root that `main.tsx` mounts into. */
export const APP_ROOT_ID = "root";

/** `#hub-layer-<name>`; P1A's experience switch and P1D's portal host read the transition root by this id. */
export function layerRootId(name: LayerRootName): string {
  return `hub-layer-${name}`;
}

export type LayerRoots = Readonly<Record<LayerRootName, HTMLElement>>;

/**
 * Creates the missing layer roots as `<body>` children in table order and
 * returns all of them. Idempotent: roots that exist (a second call, hot
 * reload, a gallery page that never ran `mountDesktopApp`) are reused.
 */
export function createLayerRoots(doc: Document): LayerRoots {
  const roots = {} as Record<LayerRootName, HTMLElement>;
  for (const name of LAYER_ROOT_NAMES) {
    let root = doc.getElementById(layerRootId(name));
    if (root === null) {
      root = doc.createElement("div");
      root.id = layerRootId(name);
      doc.body.append(root);
    }
    root.dataset.hubLayerRoot = name;
    roots[name] = root;
  }
  const app = doc.getElementById(APP_ROOT_ID);
  if (app !== null) app.dataset.hubLayerRoot = "app";
  return roots;
}

let cachedRoots: LayerRoots | null = null;

/**
 * The layer roots of this document, created on first use. Services outside
 * React (the toast and confirmation hosts' consumers, the experience switch)
 * and pages mounted without `mountDesktopApp` use this; it returns null only
 * without a DOM (markup tests).
 */
export function getLayerRoots(): LayerRoots | null {
  if (typeof document === "undefined") return null;
  if (cachedRoots === null || !cachedRoots.floating.isConnected) {
    cachedRoots = createLayerRoots(document);
  }
  return cachedRoots;
}

/** What a subtree portals into: the app's roots, or a modal root at depth 1 or 2. */
export interface LayerScope {
  /** 0 outside dialogs; 1 or 2 inside a modal dialog at that depth. */
  modalDepth: 0 | 1 | 2;
  roots: LayerRoots | null;
}

export const LayerScopeContext = createContext<LayerScope>({ modalDepth: 0, roots: null });

/** Names a portal may ask for; inside a modal, the in-dialog ones resolve to that dialog's root. */
export type LayerRequest = LayerRootName | "modal";

/**
 * The container a portal renders into. Inside a modal dialog (depth n),
 * floating surfaces, tooltips and drag previews resolve to `modal-n`, so they
 * stay above the dialog and are never made inert with the layers below it.
 * `"modal"` asks for the root one depth above the current scope (a dialog's
 * own root). Returns null without a DOM (markup tests render with
 * `portal={false}`).
 */
export function useLayerRoot(layer: LayerRequest = "floating"): HTMLElement | null {
  const scope = useContext(LayerScopeContext);
  return resolveLayerRoot(scope, layer);
}

/** The modal depth of the enclosing dialog (0 outside dialogs). */
export function useModalDepth(): 0 | 1 | 2 {
  return useContext(LayerScopeContext).modalDepth;
}

export function resolveLayerRoot(scope: LayerScope, layer: LayerRequest): HTMLElement | null {
  const roots = scope.roots ?? getLayerRoots();
  if (roots === null) return null;
  if (layer === "modal") return roots[modalRootName(Math.min(2, scope.modalDepth + 1))];
  if (scope.modalDepth > 0 && (layer === "floating" || layer === "tooltip" || layer === "drag")) {
    return roots[modalRootName(scope.modalDepth)];
  }
  return roots[layer];
}

export function modalRootName(depth: number): "modal-1" | "modal-2" {
  return depth >= 2 ? "modal-2" : "modal-1";
}

/** The local order of a portaled part inside a modal root (design-system 7.1). */
export type LayerSlot = "scrim" | "content" | "floating" | "tooltip";
