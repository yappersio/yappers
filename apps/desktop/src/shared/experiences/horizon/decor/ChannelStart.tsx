// Horizon's beginning of a channel (design-system 4.4 "Channel start"): a
// small beacon standing on an arc of the limb, the Space's place in its lens,
// above the channel's name in the channel-title role. The sentence under it
// and the block's placement belong to the timeline head. The concept's "No
// messages yet" is not drawn here: the block also heads channels that have
// history (it shows once the oldest page is loaded).

import type { ChannelStartProps } from "../../../theme/decorSlots";
import { userTextLang } from "../../../theme/userTextLang";
import { useLens } from "./useLens";

export function ChannelStart({ channel, place }: ChannelStartProps) {
  const lens = useLens(place);
  return (
    <div data-scope="channel-start" data-part="root">
      <span data-scope="channel-start" data-part="motif" data-decor="" aria-hidden="true">
        <svg data-part="arc" viewBox="0 0 120 40" focusable="false">
          <path data-part="limb" d="M2 34 Q60 10 118 34" />
        </svg>
        <span data-scope="channel-start" data-part="beacon">
          {lens !== null && <img src={lens} alt="" draggable={false} />}
        </span>
      </span>
      <span data-scope="channel-start" data-part="title" data-type="channel-title" data-truncate="">
        #<span lang={userTextLang(channel.name)}>{channel.name}</span>
      </span>
    </div>
  );
}
