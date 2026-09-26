// Open Sky's beginning of a channel (design-system 4.1 "Channel start"; the
// mockup's `.empty`): a round window onto the Space's place, 96 px with a
// white rim and a soft shadow, above "Welcome to #name" in Monda 20/26. The
// sentence under it and the block's placement belong to the timeline head.

import { useI18n } from "../../../../i18n/I18nProvider";
import type { ChannelStartProps } from "../../../theme/decorSlots";
import { userTextLang } from "../../../theme/userTextLang";
import { PlaceView } from "./SpaceSwitcher";

/** The window's edge (the mockup's `.empty__win`). */
const WINDOW_PX = 96;

/** The catalog's title split around its `{name}`. */
function aroundName(template: string): [before: string, after: string] {
  const at = template.indexOf("{name}");
  return at < 0 ? [template, ""] : [template.slice(0, at), template.slice(at + "{name}".length)];
}

export function ChannelStart({ channel, place }: ChannelStartProps) {
  const { messages } = useI18n();
  const [before, after] = aroundName(messages.experienceSky.channelStart);
  return (
    <div data-scope="channel-start" data-part="root">
      <span data-scope="channel-start" data-part="window" data-hub-art="" aria-hidden="true">
        <PlaceView place={place} w={WINDOW_PX} h={WINDOW_PX} framing="start" />
      </span>
      <span data-scope="channel-start" data-part="title" data-truncate="">
        {before}
        <span lang={userTextLang(channel.name)}>{channel.name}</span>
        {after}
      </span>
    </div>
  );
}
