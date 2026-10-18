// Aperture's Space peek (design-system 4.3.1 "SpacePeek"; the mockup's lens
// tooltips, "Tokyo Crew, you are here"): hovering a lens opens a white
// card, 256 wide, radius 12, with a 72 px lens onto the place (metal ring,
// the sharp picture at the lens framing) beside the Space's name in Display
// 17 and one facts line of what is known: the channel count, the unread
// total when the channel list is cached, "You are here" for the current
// Space, voice when this device is in it. The card's 160 ms fade is the
// hover card's.

import { useI18n } from "../../../../i18n/I18nProvider";
import type { SpacePeekProps } from "../../../theme/decorSlots";
import { titleTextLang } from "../../../theme/userTextLang";
import { placeFramings } from "../art/renderPlace";
import { Aperture } from "./aperture";
import { RING_PX } from "./SpaceSwitcher";

/** The peek's lens (design-system 4.3.1: 72 px). */
const LENS = 72;

export function SpacePeek({ item, anchor }: SpacePeekProps) {
  const { messages } = useI18n();
  const shell = messages.shell.peek;
  const text = messages.experienceLens.peek;
  const current = anchor?.getAttribute("aria-current") === "page";
  const facts = [shell.channels(item.channelCount)];
  if (item.unread !== null && item.unread > 0) facts.push(shell.unread(item.unread));
  if (current) facts.push(text.here);
  else if (item.voiceLive === true) facts.push(shell.voiceHere);
  const glass = LENS - 2 * RING_PX;
  const framings = placeFramings(item.place);
  return (
    <div data-scope="space-peek" data-part="root" data-current={current ? "" : undefined}
      className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-root"
    >
      <span data-scope="space-peek" data-part="lens" aria-hidden="true"
        className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-lens"
      >
        <span data-scope="space-peek" data-part="glass"
          className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-glass"
        >
          {item.syncing === null && (
            <Aperture place={item.place} w={glass} h={glass} width={framings.lens.k * glass * 0.55} f={framings.lens.f} />
          )}
        </span>
      </span>
      <span data-scope="space-peek" data-part="text"
        className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-text"
      >
        <span data-scope="space-peek" data-part="name" data-truncate="" lang={titleTextLang(item.name)}
          className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-name"
        >
          {item.name}
        </span>
        <span data-scope="space-peek" data-part="facts" data-type="meta"
          className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-facts"
        >
          {facts.join(" \u00b7 ")}
        </span>
      </span>
    </div>
  );
}
