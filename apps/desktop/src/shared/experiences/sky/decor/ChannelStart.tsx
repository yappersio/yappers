// Open Sky's beginning-of-channel mark (design-system 4.1, compacted in
// THEME2): a small round window onto the Space's place. The words sit in the
// timeline head, the same in every look.

import type { ChannelStartProps } from "../../../theme/decorSlots";
import { PlaceView } from "./SpaceSwitcher";

/** The window's size: an icon beside two short lines, never a hero. */
const WINDOW_PX = 40;

export function ChannelStart({ place }: ChannelStartProps) {
  return (
    <span data-scope="channel-start" data-part="root" aria-hidden="true"
      className="hub-has-scope hub-scope-channel-start hub-has-part hub-part-root"
    >
      <span data-scope="channel-start" data-part="window" data-hub-art=""
        className="hub-has-scope hub-scope-channel-start hub-has-part hub-part-window"
      >
        <PlaceView place={place} w={WINDOW_PX} h={WINDOW_PX} framing="start" />
      </span>
    </span>
  );
}
