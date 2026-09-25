// Default beginning-of-channel block (design-system 2.7): the channel name in
// the channel-title role. The sentence around it belongs to the timeline
// head; packs replace this block with their own motif.

import { userTextLang } from "../userTextLang";
import type { ChannelStartProps } from "../decorSlots";

export function ChannelStart({ channel }: ChannelStartProps) {
  return (
    <div data-scope="channel-start" data-part="root">
      <span data-part="title" data-type="channel-title" data-truncate="">
        #<span lang={userTextLang(channel.name)}>{channel.name}</span>
      </span>
    </div>
  );
}
