import { Ban } from "lucide-react";
import { forwardRef, useId, type KeyboardEvent } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";

export interface ScopedBlockedBarProps {
  /** How many messages the row stands for. */
  count: number;
  /** The messages show below the row. */
  shown: boolean;
  /** The id of the element that holds the shown messages (`aria-controls` while shown). */
  controls?: string;
  onToggle(): void;
  onKeyDown?(event: KeyboardEvent<HTMLButtonElement>): void;
}

/**
 * The row that stands in for messages from someone the reader blocked (plan
 * slice S40), as Discord collapses them: "N messages from someone you
 * blocked" and Show, which turns into Hide while they show. One line of a
 * fixed height in every state, so showing or hiding never moves the row
 * itself. The ref is the toggle's (list keyboards move focus onto it).
 */
export const ScopedBlockedBar = forwardRef<HTMLButtonElement, ScopedBlockedBarProps>(
  function ScopedBlockedBar({ count, shown, controls, onToggle, onKeyDown }, ref) {
    const { messages } = useI18n();
    const text = messages.scopedSpaces;
    const labelId = useId();
    return (
      <div data-scope="blocked-messages" data-part="bar" data-state={shown ? "open" : "closed"}>
        <span data-scope="blocked-messages" data-part="icon" aria-hidden="true">
          <Ban size={14} />
        </span>
        <span
          id={labelId}
          data-scope="blocked-messages"
          data-part="label"
          data-type="meta"
          data-truncate=""
        >
          {text.blockedMessages(count)}
        </span>
        <HubButton
          ref={ref}
          type="button"
          variant="link"
          size="xs"
          aria-expanded={shown}
          aria-controls={shown ? controls : undefined}
          aria-describedby={labelId}
          onClick={onToggle}
          onKeyDown={onKeyDown}
        >
          {shown ? text.blockedHide : text.blockedShow}
        </HubButton>
      </div>
    );
  },
);

/**
 * The small "Blocked" notice beside a voice participant's name (plan slice
 * S40): the participant stays in the channel, and this device plays nothing
 * of it, which the notice says for assistive technology too.
 */
export function ScopedVoiceBlockedTag() {
  const { messages } = useI18n();
  const text = messages.voice;
  return (
    <span data-scope="voice-blocked" data-part="root">
      <Ban aria-hidden="true" size={12} />
      <span data-scope="voice-blocked" data-part="label" data-type="badge">
        {text.blocked}
      </span>
      <HubVisuallyHidden>{text.blockedHint}</HubVisuallyHidden>
    </span>
  );
}
