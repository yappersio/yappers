// Default beginning-of-channel mark (design-system 2.7, compacted in THEME2): a
// small "#" tile. The welcome, the start line and the encryption note belong
// to the timeline head (ScopedChannelView), the same words in every look;
// packs replace this mark with their own small motif.

import type { ChannelStartProps } from "../decorSlots";

export function ChannelStart(_props: ChannelStartProps) {
  return (
    <span data-scope="channel-start" data-part="root" aria-hidden="true">
      <span data-scope="channel-start" data-part="mark">
        #
      </span>
    </span>
  );
}
