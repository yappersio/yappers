import { useI18n } from "../../i18n/I18nProvider";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";

/**
 * The line on a DM the author's AI agent wrote through their bot: the AI badge and "Sent by
 * <bot> for <person>". The bot name is the author's own text, shown as text only. `person` is
 * `null` on your own message ("for you").
 */
export function AiSentMarker({ botName, person }: { botName: string; person: string | null }) {
  const { messages } = useI18n();
  const label = person === null
    ? messages.bots.aiSent.forYou(botName)
    : messages.bots.aiSent.forPerson(botName, person);
  return (
    <span data-scope="message-row" data-part="marker" data-marker="ai-sent" data-type="caption"
      className="hub-has-scope hub-scope-message-row hub-has-part hub-part-marker">
      <HubBadge kind="label" tone="warning" size="xs" value={messages.people.aiBadge} />
      {label}
    </span>
  );
}
