// Aperture's beginning of a channel (design-system 4.3 "Channel start"; the
// mockup's `.intro`): an 84 px lens onto the Space's place (the lens
// framing at 0.55 of its zoom, sharp), "Welcome to #name" in Display 24/30,
// and the channel's promise: it lives on its members' devices and syncs
// whenever two of them meet (true: history is kept on members' devices and
// exchanged between them). The concept puts the channel's topic and member
// count before that sentence; the slot does not carry them, so they are left
// out. The block is the whole beginning: the skin hides the timeline head's
// own sentence under it.

import { useI18n } from "../../../../i18n/I18nProvider";
import type { ChannelStartProps } from "../../../theme/decorSlots";
import { userTextLang } from "../../../theme/userTextLang";
import { placeFramings } from "../art/renderPlace";
import { Aperture } from "./aperture";

/** The lens (`.intro .lens`: 84 px with a 3 px ring, a 78 px glass). */
const GLASS = 78;

/** The catalog's title split around its `{name}`. */
function aroundName(template: string): [before: string, after: string] {
  const at = template.indexOf("{name}");
  return at < 0 ? [template, ""] : [template.slice(0, at), template.slice(at + "{name}".length)];
}

export function ChannelStart({ channel, place }: ChannelStartProps) {
  const { messages } = useI18n();
  const text = messages.experienceLens.channelStart;
  const [before, after] = aroundName(text.title);
  const framings = placeFramings(place);
  return (
    <div data-scope="channel-start" data-part="root">
      <span data-scope="channel-start" data-part="lens" aria-hidden="true">
        <span data-scope="channel-start" data-part="glass">
          <Aperture place={place} w={GLASS} h={GLASS} width={framings.lens.k * GLASS * 0.55} f={framings.lens.f} />
        </span>
      </span>
      <p data-scope="channel-start" data-part="title" data-type="display">
        {before}
        <span lang={userTextLang(channel.name)}>{channel.name}</span>
        {after}
      </p>
      <p data-scope="channel-start" data-part="text">
        {text.body}
      </p>
    </div>
  );
}
