// Aperture's beginning-of-channel mark (design-system 4.3, compacted in
// THEME2): a small lens onto the Space's place. The words sit in the timeline
// head, the same in every look.

import type { ChannelStartProps } from "../../../theme/decorSlots";
import { placeFramings } from "../art/renderPlace";
import { Aperture } from "./aperture";

/** The lens's glass: an icon beside two short lines, never a hero. */
const GLASS = 40;

export function ChannelStart({ place }: ChannelStartProps) {
  const framings = placeFramings(place);
  return (
    <span data-scope="channel-start" data-part="root" aria-hidden="true"
      className="hub-has-scope hub-scope-channel-start hub-has-part hub-part-root"
    >
      <span data-scope="channel-start" data-part="lens"
        className="hub-has-scope hub-scope-channel-start hub-has-part hub-part-lens"
      >
        <span data-scope="channel-start" data-part="glass"
          className="hub-has-scope hub-scope-channel-start hub-has-part hub-part-glass"
        >
          <Aperture place={place} w={GLASS} h={GLASS} width={framings.lens.k * GLASS * 0.55} f={framings.lens.f} />
        </span>
      </span>
    </span>
  );
}
