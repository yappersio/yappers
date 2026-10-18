import { Lock } from "lucide-react";

import { useI18n } from "../../i18n/I18nProvider";
import { useDecor } from "../../shared/theme/decorSlots";
import { titleTextLang } from "../../shared/theme/userTextLang";
import type { PlaceRef } from "../../state/appearance/spaceArtStore";

/** Stands in for the channel name in a catalog sentence, so the name gets its own `lang`. */
const NAME_SLOT = "\u0001";

/**
 * A channel's start (THEME2, compacted at the owner's request): the look's small mark (the
 * pack's `ChannelStart`, decorative), then two short lines in every look -- the welcome, and
 * the start with the encryption note. No poster heading, no line repeating another.
 */
export function ScopedChannelStart({
  channel,
  space,
  place,
}: {
  channel: { id: string; name: string };
  space: { id: string; name: string };
  place: PlaceRef;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const ChannelStart = useDecor("ChannelStart");
  const [before, after] = text.emptyChannelWelcome(NAME_SLOT).split(NAME_SLOT);
  return (
    <div data-scope="space-channel" data-part="start"
      className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-start"
    >
      <span data-scope="space-channel" data-part="start-mark"
        className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-start-mark"
      >
        <ChannelStart channel={channel} space={space} place={place} />
      </span>
      <div data-scope="space-channel" data-part="start-copy"
        className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-start-copy"
      >
        <p data-scope="space-channel" data-part="start-title" data-type="panel-title"
          className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-start-title"
        >
          {before}
          <span lang={titleTextLang(channel.name)}>{channel.name}</span>
          {after}
        </p>
        <p data-scope="space-channel" data-part="start-line" data-type="caption"
          className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-start-line"
        >
          <span>{text.channelStartLine}</span>
          <span data-scope="space-channel" data-part="start-e2ee"
            className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-start-e2ee"
          >
            <Lock aria-hidden="true" size={12} />
            {text.channelE2eeNote}
          </span>
        </p>
      </div>
    </div>
  );
}
