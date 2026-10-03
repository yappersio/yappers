// A Space invitation link inside a message's text (test round 1, T7). A link is thousands of
// letters long, so the text shows its start and an ellipsis (the whole link stays in the page, so
// selecting and copying give it whole), and a screen reader is told what it is instead of being
// read the letters. Its card, under the text, is where the reader acts on it.

import { useI18n } from "../../i18n/I18nProvider";
import type { AtomNode } from "../../shared/ui/composite/messageMarkup/markupText";

export function SpaceLinkChip({ atom }: { atom: AtomNode }) {
  const { messages } = useI18n();
  return (
    <span
      role="img"
      aria-label={messages.messageBody.spaceLink.label}
      data-scope="message-markup"
      data-part="space-link"
      className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-space-link"
    >
      <span data-scope="message-markup" data-part="space-link-text" dir="ltr"
        className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-space-link-text"
      >
        {atom.text}
      </span>
    </span>
  );
}
