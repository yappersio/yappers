// #37: a message's info: when its author sent it (the author's clock, the timeline's order) and,
// for someone else's message, when this device received it (this device's clock). The two differ
// by the delivery time and by how far the two clocks are apart, so the note says whose each is.

import { formatDateTime } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";

export function MessageInfoDialog({ open, onClose, sentAtMs, receivedAtMs, friendName, friendCopy = false }: {
  open: boolean;
  onClose(): void;
  sentAtMs: number;
  /** `null` for this account's own message, or when this device does not know it. */
  receivedAtMs: number | null;
  /** #182: the friend's name, for a message that came from their shared copy. */
  friendName?: string;
  friendCopy?: boolean;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.messages;
  return (
    <HubDialog open={open} onClose={onClose} size="sm" title={text.messageInfo} closeLabel={messages.common.close}>
      <dl data-scope="message-info" data-part="list" className="hub-has-scope hub-scope-message-info hub-has-part hub-part-list">
        {friendCopy && friendName !== undefined && (
          <div data-scope="message-info" data-part="row" data-field="friend-copy" className="hub-has-scope hub-scope-message-info hub-has-part hub-part-row">
            <dt>{text.messageSource}</dt>
            <dd>{text.historyShare.messageInfo(friendName)}</dd>
          </div>
        )}
        <div data-scope="message-info" data-part="row" className="hub-has-scope hub-scope-message-info hub-has-part hub-part-row">
          <dt>{text.messageSentAt}</dt>
          <dd data-numeric="">{formatDateTime(sentAtMs, localeTag)}</dd>
        </div>
        {receivedAtMs !== null && (
          <div data-scope="message-info" data-part="row" className="hub-has-scope hub-scope-message-info hub-has-part hub-part-row">
            <dt>{text.messageReceivedAt}</dt>
            <dd data-numeric="">{formatDateTime(receivedAtMs, localeTag)}</dd>
          </div>
        )}
      </dl>
      {receivedAtMs !== null && (
        <p data-type="caption" data-scope="message-info" data-part="note" className="hub-has-scope hub-scope-message-info hub-has-part hub-part-note">
          {text.messageInfoClockNote}
        </p>
      )}
    </HubDialog>
  );
}
