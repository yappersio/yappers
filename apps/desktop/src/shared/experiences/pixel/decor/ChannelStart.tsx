// Pixel City's channel start (design-system 4.5 "Channel start"; the
// mockup's `.chstart`): the Space's landmark sprite on a framed 72 px plate
// of sky bands and rooftop, "Welcome to #general" in Monda 24, and the line
// under it, which states what is true of a Space's channel: its messages are
// end-to-end encrypted and live on members' devices (mailboxes may also
// hold sealed copies, so it never says "not on a server").

import { useI18n } from "../../../../i18n/I18nProvider";
import type { ChannelStartProps } from "../../../theme/decorSlots";
import { userTextLang } from "../../../theme/userTextLang";
import { derivePlace } from "../../../ui/art/placeModel";
import { landmarkSprite } from "../art/sprites";
import { PixelSprite } from "./PixelSprite";

/** Splits a catalogue line at `{name}`: the parts around the name. */
function around(template: string, key: string): [string, string] {
  const at = template.indexOf(key);
  return at < 0 ? [template, ""] : [template.slice(0, at), template.slice(at + key.length)];
}

export function ChannelStart({ channel, space, place }: ChannelStartProps) {
  const { messages } = useI18n();
  const text = messages.experiencePixel.channelStart;
  const [lead, tail] = around(text.welcome, "{name}");
  const [before, after] = around(text.body, "{space}");
  return (
    <div data-scope="channel-start" data-part="root">
      <span data-scope="channel-start" data-part="art" aria-hidden="true">
        <PixelSprite sprite={landmarkSprite(derivePlace(place))} />
      </span>
      <p data-scope="channel-start" data-part="title" data-type="page-title">
        {lead}
        <span lang={userTextLang(channel.name)}>{channel.name}</span>
        {tail}
      </p>
      <p data-scope="channel-start" data-part="body">
        {before}
        <span lang={userTextLang(space.name)}>{space.name}</span>
        {after}
      </p>
    </div>
  );
}
