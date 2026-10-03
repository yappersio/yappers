// A spoiler in a message (`||like this||`): its content stays hidden, as a block in the look's own
// style, until the reader presses it, and then stays shown for as long as the row stays. While
// hidden, the content is out of the accessibility tree and cannot be selected, and a press on a
// link inside it reveals the spoiler instead of opening the link. Hidden and shown are one tree:
// only the state attribute changes, so the look can fade the cover with opacity.

import { useState, type KeyboardEvent, type MouseEvent, type ReactNode } from "react";

import { useI18n } from "../../../../i18n/I18nProvider";

export function MarkupSpoiler({ children }: { children: ReactNode }) {
  const { messages } = useI18n();
  const [revealed, setRevealed] = useState(false);

  function reveal(event: MouseEvent<HTMLElement> | KeyboardEvent<HTMLElement>): void {
    event.preventDefault();
    event.stopPropagation();
    setRevealed(true);
  }

  return (
    <span
      role={revealed ? undefined : "button"}
      tabIndex={revealed ? undefined : 0}
      aria-label={revealed ? undefined : messages.messageBody.markup.spoilerHidden}
      data-scope="message-markup"
      data-part="spoiler"
      data-state={revealed ? "revealed" : "hidden"}
      onClickCapture={revealed ? undefined : reveal}
      onKeyDown={
        revealed
          ? undefined
          : (event) => {
              if (event.key === "Enter" || event.key === " ") reveal(event);
            }
      }
      className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-spoiler"
    >
      <span
        data-scope="message-markup"
        data-part="spoiler-content"
        aria-hidden={revealed ? undefined : true}
        className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-spoiler-content"
      >
        {children}
      </span>
    </span>
  );
}
