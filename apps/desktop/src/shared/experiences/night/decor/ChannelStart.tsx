// Night Transit's beginning-of-channel mark (design-system 4.2, compacted in
// THEME2): the first stop on the Space's line. The words sit in the timeline
// head, the same in every look.

import type { CSSProperties } from "react";

import type { ChannelStartProps } from "../../../theme/decorSlots";
import { lineColor } from "../palettes";

export function ChannelStart({ space, place }: ChannelStartProps) {
  return (
    <span
      data-scope="channel-start"
      data-part="root"
      aria-hidden="true"
      style={{ "--night-line": lineColor(space.id, place) } as CSSProperties}
    >
      <span data-scope="channel-start" data-part="map">
        <i data-part="rail" />
        <b data-part="stop" />
        <i data-part="rail" />
      </span>
    </span>
  );
}
