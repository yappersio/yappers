// Default frame (design-system 2.7): the element with no corner decorators.
// Packs add decorative corner parts (`data-decor`, `aria-hidden`) around the
// children; the children themselves are never decoration.

import type { FrameProps } from "../decorSlots";

export function Frame({ as: Element, children }: FrameProps) {
  return (
    <Element data-scope="frame" data-part="root" className="hub-has-scope hub-scope-frame hub-has-part hub-part-root">
      {children}
    </Element>
  );
}
