// Relay's channel origin (design-system 4.6 "Channel origin"; the mockup's
// `section.origin`): a big lime chamfered "#", the kicker "START OF CHANNEL",
// "WELCOME TO #GENERAL" in condensed 50, then a seeded barcode, the facts the
// app can state in Fira caps ("E2EE // HISTORY LIVES ON MEMBERS' DEVICES": a
// Space's channels are end-to-end encrypted) and a hazard strip. The
// concept's channel number, creation date, description and member count
// need props the slot does not carry yet, so they are left out.

import { useI18n } from "../../../../i18n/I18nProvider";
import type { ChannelStartProps } from "../../../theme/decorSlots";
import { userTextLang } from "../../../theme/userTextLang";
import { HubVisuallyHidden } from "../../../ui/primitive/HubVisuallyHidden";
import { aroundName } from "../catalogParts";
import { Barcode } from "./Texture";

export function ChannelStart({ channel, space }: ChannelStartProps) {
  const { messages } = useI18n();
  const text = messages.experienceRelay.channelStart;
  const encryption = messages.experienceRelay.encryption;
  const [lead, tail] = aroundName(text.welcome);
  return (
    <div data-scope="channel-start" data-part="root">
      <span data-scope="channel-start" data-part="mark" aria-hidden="true">
        #
      </span>
      <p data-scope="channel-start" data-part="kicker">
        {text.kicker}
      </p>
      <p data-scope="channel-start" data-part="title" data-type="display">
        {lead}
        <span lang={userTextLang(channel.name)}>{channel.name}</span>
        {tail}
      </p>
      <div data-scope="channel-start" data-part="bar">
        <Barcode seed={`origin-${space.id}`} width={96} height={16} />
        <span data-scope="channel-start" data-part="facts">
          <span aria-hidden="true">{encryption.short}</span>
          <HubVisuallyHidden>{`${encryption.full}.`}</HubVisuallyHidden>
          <i aria-hidden="true">{" // "}</i>
          {text.history}
        </span>
        <i data-scope="channel-start" data-part="hazard" data-decor="" aria-hidden="true" />
      </div>
    </div>
  );
}
