// Relay's beginning-of-channel mark (design-system 4.6 "Channel origin",
// compacted in THEME2 at the owner's request): the lime chamfered "#" tile,
// small. The welcome, the start line and the encryption note sit in the
// timeline head, the same words in every look; no poster heading, barcode or
// hazard row repeats them.

import type { ChannelStartProps } from "../../../theme/decorSlots";

export function ChannelStart(_props: ChannelStartProps) {
  return (
    <span data-scope="channel-start" data-part="root" aria-hidden="true"
      className="hub-has-scope hub-scope-channel-start hub-has-part hub-part-root"
    >
      <span data-scope="channel-start" data-part="mark"
        className="hub-has-scope hub-scope-channel-start hub-has-part hub-part-mark"
      >
        #
      </span>
    </span>
  );
}
