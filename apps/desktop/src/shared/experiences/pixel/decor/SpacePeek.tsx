// Pixel City's Space peek (design-system 4.5.1 "SpacePeek"): a framed card
// 248 wide -- the landmark sprite at twice its skyline size standing on a
// mini sky band, the name in Monda 17, the facts in condensed caps. Real
// facts only: the channel count, the unread total when there is any, voice
// when this device is in it, and ownership. The card steps open in 2 steps
// (the hover card's own opening, quantised by the pack's motion profile).

import { peekLeadFact } from "../../../../app/shell/syncingSpaceModel";
import { useI18n } from "../../../../i18n/I18nProvider";
import type { SpacePeekProps } from "../../../theme/decorSlots";
import { useSpaceBuildingSprite } from "./barBuildings";
import { PixelSprite } from "./PixelSprite";

export function SpacePeek({ item }: SpacePeekProps) {
  const { messages } = useI18n();
  const text = messages.experiencePixel.peek;
  const sprite = useSpaceBuildingSprite(item);
  const facts: string[] = [peekLeadFact(item, text.channels, messages.shell.spaceHeader.syncing)];
  if (item.unread !== null && item.unread > 0) facts.push(text.unread(item.unread));
  if (item.voiceLive === true) facts.push(text.voice);
  if (item.owner) facts.push(text.owner);
  return (
    <div data-scope="space-peek" data-part="root" data-decor-host="pixel"
      className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-root"
    >
      <span data-scope="space-peek" data-part="art" aria-hidden="true"
        className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-art"
      >
        <PixelSprite sprite={sprite} unit={2} />
      </span>
      <p data-scope="space-peek" data-part="name" data-user-text=""
        className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-name"
      >
        {item.name}
      </p>
      <ul data-scope="space-peek" data-part="facts"
        className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-facts"
      >
        {facts.map((fact) => (
          <li key={fact}>{fact}</li>
        ))}
      </ul>
    </div>
  );
}
