// Horizon's frame (design-system 4.4.1 "Frame"): the specular rim of the
// glass (a static gradient border) on panels, dialogs and cards, as a
// decorative layer beside the children, which are never decoration.

import type { FrameProps } from "../../../theme/decorSlots";

export function Frame({ as: Element, children }: FrameProps) {
  return (
    <Element data-scope="frame" data-part="root" className="hub-has-scope hub-scope-frame hub-has-part hub-part-root">
      <span data-scope="frame" data-part="rim" data-decor="" aria-hidden="true" className="hub-has-scope hub-scope-frame hub-has-part hub-part-rim" />
      {children}
    </Element>
  );
}
