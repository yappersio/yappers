// Pixel City's frame (design-system 4.5.1 "Frame"; the mockup's `.pfs` and
// `.pc2`): the element framed one pixel unit outside its box by four hard
// shadows (the corner pixels stay empty, a one-step notch) on a two-unit
// shelf, with the inner corner pixels that make the notch a two-step pixel
// radius. The frame and the corner pixels are the skin's (`data-frame`);
// the children never are decoration.

import type { FrameProps } from "../../../theme/decorSlots";

export function Frame({ as: Element, children }: FrameProps) {
  return (
    <Element data-scope="frame" data-part="root" data-frame="pixel" className="hub-has-scope hub-scope-frame hub-has-part hub-part-root">
      <i data-scope="frame" data-part="corners" data-decor="" aria-hidden="true" className="hub-has-scope hub-scope-frame hub-has-part hub-part-corners" />
      {children}
    </Element>
  );
}
