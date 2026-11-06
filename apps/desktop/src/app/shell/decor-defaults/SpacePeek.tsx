// Default Space peek (design-system 2.7, 9.5): the switcher item's hover card
// with real facts only -- the name, the unread total when the channel list is
// cached, and voice when this device is in it. Nothing is guessed.

import { useI18n } from "../../../i18n/I18nProvider";
import type { SpacePeekProps } from "../../../shared/theme/decorSlots";
import { peekLeadFact } from "../syncingSpaceModel";

export function SpacePeek({ item }: SpacePeekProps) {
  const { messages } = useI18n();
  const text = messages.shell.peek;
  const facts: string[] = [peekLeadFact(item, text.channels, messages.shell.spaceHeader.syncing)];
  if (item.unread !== null) facts.push(text.unread(item.unread));
  if (item.voiceLive === true) facts.push(text.voiceHere);
  if (item.owner) facts.push(text.owner);
  return (
    <div data-scope="space-peek" data-part="root"
      className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-root"
    >
      <p data-scope="space-peek" data-part="name" data-type="panel-title" data-user-text=""
        className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-name"
      >
        {item.name}
      </p>
      {facts.length > 0 && (
        <ul data-scope="space-peek" data-part="facts"
          className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-facts"
        >
          {facts.map((fact) => (
            <li key={fact} data-type="caption">
              {fact}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
