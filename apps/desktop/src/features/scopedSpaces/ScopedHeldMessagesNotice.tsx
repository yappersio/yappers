import { MessageSquareWarning } from "lucide-react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";

/**
 * "3 held messages - Review" above a Space's channels for the members who may approve them (0.0.1
 * test #51); nothing shows with none waiting. Review opens the Space settings at Moderation, where
 * the queue lists every held message.
 */
export function ScopedHeldMessagesNotice({ count, onReview }: { count: number; onReview(): void }) {
  const text = useI18n().messages.wordFilter.section;
  if (count === 0) return null;
  return (
    <div data-scope="held-notice" data-part="root" role="status"
      className="hub-has-scope hub-scope-held-notice hub-has-part hub-part-root">
      <MessageSquareWarning aria-hidden="true" size={16} />
      <span data-scope="held-notice" data-part="text" className="hub-has-scope hub-scope-held-notice hub-has-part hub-part-text">
        {text.heldNotice(count)}
      </span>
      <HubButton variant="secondary" size="sm" onClick={onReview}>
        {text.heldNoticeReview}
      </HubButton>
    </div>
  );
}
