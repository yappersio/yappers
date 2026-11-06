import { useI18n } from "../../i18n/I18nProvider";
import { useDecor } from "../../shared/theme/decorSlots";
import type { PlaceRef } from "../../state/appearance/spaceArtStore";

/** Stands in for the channel name in a catalog sentence, so the name gets its own `lang`. */
const NAME_SLOT = "\u0001";

/**
 * A channel's start (THEME2, compacted at the owner's request): the look's small mark (the
 * pack's `ChannelStart`, decorative), then two short lines in every look -- the welcome, and
 * the start. No poster heading, no line repeating another. A group chat greets as a group (test
 * 0.0.1 #78): its own words, and no channel mark.
 */
export function ScopedChannelStart({
  channel,
  space,
  place,
  group = false,
}: {
  channel: { id: string; name: string };
  space: { id: string; name: string };
  place: PlaceRef;
  group?: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const ChannelStart = useDecor("ChannelStart");
  const welcome = group ? text.groupStartWelcome : text.emptyChannelWelcome;
  const [before, after] = welcome(NAME_SLOT).split(NAME_SLOT);
  return (
    <div data-scope="space-channel" data-part="start"
      className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-start"
    >
      {!group && (
        <span data-scope="space-channel" data-part="start-mark"
          className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-start-mark"
        >
          <ChannelStart channel={channel} space={space} place={place} />
        </span>
      )}
      <div data-scope="space-channel" data-part="start-copy"
        className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-start-copy"
      >
        <p data-scope="space-channel" data-part="start-title" data-type="panel-title"
          className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-start-title"
        >
          {before}
          <span data-user-text="">{channel.name}</span>
          {after}
        </p>
        <p data-scope="space-channel" data-part="start-line" data-type="caption"
          className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-start-line"
        >
          {group ? text.groupStartLine : text.channelStartLine}
        </p>
      </div>
    </div>
  );
}
