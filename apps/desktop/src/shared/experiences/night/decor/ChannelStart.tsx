// Night Transit beginning of a channel (design-system 4.2; the mockup's
// `.empty`): the channel as a station on its line -- a line, a white stop
// ringed in the Space's line colour, the line again -- above "This is the
// start of #name" in the channel-title role and the channel's promise: every
// message syncs peer to peer and stays end-to-end encrypted (true for Space
// channels). The block is the whole beginning: the skin hides the timeline
// head's own sentence under it.

import type { CSSProperties } from "react";

import { useI18n } from "../../../../i18n/I18nProvider";
import type { ChannelStartProps } from "../../../theme/decorSlots";
import { lineColor } from "../palettes";

export function ChannelStart({ channel, space, place }: ChannelStartProps) {
  const { messages } = useI18n();
  const text = messages.experienceNight.channelStart;
  return (
    <div
      data-scope="channel-start"
      data-part="root"
      style={{ "--night-line": lineColor(space.id, place) } as CSSProperties}
    >
      <span data-scope="channel-start" data-part="map" aria-hidden="true">
        <i data-part="rail" />
        <b data-part="stop" />
        <i data-part="rail" />
      </span>
      <span data-scope="channel-start" data-part="title" data-type="channel-title">
        {text.title(channel.name)}
      </span>
      <p data-scope="channel-start" data-part="e2ee">
        {text.e2ee}
      </p>
    </div>
  );
}
