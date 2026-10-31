/** The `checkVisibility` options the fallback below can answer. */
type RenderedOptions = Pick<
  CheckVisibilityOptions,
  "visibilityProperty" | "contentVisibilityAuto" | "opacityProperty"
>;

/**
 * `element.checkVisibility(options)`, the only call site for it. WebKit before 17.4 (iOS 16.4 is
 * supported) and Chrome before 105 lack it, and an unguarded call throws. There the element
 * counts as rendered when it has a box and, with `visibilityProperty`, a computed visibility of
 * `visible`; `opacityProperty` rejects zero opacity. `contentVisibilityAuto` adds nothing there:
 * WebKit before 17.4 has no `content-visibility`. Chrome 85-104 does, so a skipped element counts
 * as rendered; the app's CSS already needs Chrome 105 (`:has`, `@container`).
 */
export function isRendered(element: Element, options?: RenderedOptions): boolean {
  if (typeof element.checkVisibility === "function") return element.checkVisibility(options);
  if (element.getClientRects().length === 0) return false;
  return (!options?.opacityProperty || getComputedStyle(element).opacity !== "0") &&
    (options?.visibilityProperty !== true || getComputedStyle(element).visibility === "visible");
}
