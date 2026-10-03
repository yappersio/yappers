// Pixel City's beginning-of-channel mark (design-system 4.5, compacted in
// THEME2): the Space's landmark sprite on a small plate. The words sit in the
// timeline head, the same in every look.

import type { ChannelStartProps } from "../../../theme/decorSlots";
import { derivePlace } from "../../../ui/art/placeModel";
import { landmarkSprite } from "../art/sprites";
import { PixelSprite } from "./PixelSprite";

export function ChannelStart({ place }: ChannelStartProps) {
  return (
    <span data-scope="channel-start" data-part="root" aria-hidden="true"
      className="hub-has-scope hub-scope-channel-start hub-has-part hub-part-root"
    >
      <span data-scope="channel-start" data-part="art"
        className="hub-has-scope hub-scope-channel-start hub-has-part hub-part-art"
      >
        <PixelSprite sprite={landmarkSprite(derivePlace(place))} />
      </span>
    </span>
  );
}
