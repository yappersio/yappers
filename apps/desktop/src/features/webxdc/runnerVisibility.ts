// Whether the mini app's native view may show (note 33 section 8.3): DOM cannot draw over a
// native child, so the view hides under every modal, sheet, menu, popover, select and palette,
// and under a tooltip, hover card, docked column or toast only where it actually overlaps the
// app's box.
// Pure, so the rule is tested without a window.

import type { LayerKind } from "../../shared/ui/overlay/layerStack";

export interface ViewBox {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

/** Layers that only cover where they are: a tooltip or a note beside a control. */
const LOCAL_KINDS: ReadonlySet<LayerKind> = new Set(["tooltip", "hover-card"]);

export interface ViewVisibilityInput {
  /** The app's box in the window, or null before it is measured. */
  view: ViewBox | null;
  layers: ReadonlyArray<{ kind: LayerKind; box: ViewBox | null }>;
  /** The visible toasts' boxes. */
  toasts: readonly ViewBox[];
  /** The open docked sheets' boxes (a context or member column): they register no layer. */
  docked?: readonly ViewBox[];
}

export function overlaps(a: ViewBox, b: ViewBox): boolean {
  return a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom;
}

/** Whether nothing of the host's own UI would sit under the native view now. */
export function viewMayShow({ view, layers, toasts, docked = [] }: ViewVisibilityInput): boolean {
  if (view === null) return false;
  for (const layer of layers) {
    if (!LOCAL_KINDS.has(layer.kind)) return false;
    // A local layer still being placed has no box yet: hide until it is known.
    if (layer.box === null || overlaps(layer.box, view)) return false;
  }
  return ![...toasts, ...docked].some((box) => overlaps(box, view));
}
