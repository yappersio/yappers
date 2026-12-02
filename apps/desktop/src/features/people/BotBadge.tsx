import { useI18n } from "../../i18n/I18nProvider";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";

/**
 * The BOT badge by an automated account's name (`automatedAccounts.ts`): the design system's label
 * badge, as a member's timeout is drawn, so every look draws it in its own badge style. The badge
 * itself is hidden from screen readers; its words are read with the name, and its tooltip says
 * what a bot is.
 *
 * `ai`: an AI model operates the bot (docs/design/bot-mcp.md 5.8, the profile's AI-operated
 * flag). An AI badge follows the BOT badge, drawn the same way, with its own tooltip saying what
 * leaves the Space.
 */
export function BotBadge({ ai = false }: { ai?: boolean }) {
  const { messages } = useI18n();
  const text = messages.people;
  return (
    <>
      <HubTooltip kind="description" content={text.botBadgeHelp}>
        <span data-scope="bot-badge" data-part="root" className="hub-has-scope hub-scope-bot-badge hub-has-part hub-part-root">
          <HubBadge kind="label" tone="info" size="xs" value={text.botBadge} />
          <HubVisuallyHidden>{text.botBadgeLabel}</HubVisuallyHidden>
        </span>
      </HubTooltip>
      {ai && (
        <HubTooltip kind="description" content={text.aiBadgeHelp}>
          <span data-scope="ai-badge" data-part="root" className="hub-has-scope hub-scope-ai-badge hub-has-part hub-part-root">
            <HubBadge kind="label" tone="warning" size="xs" value={text.aiBadge} />
            <HubVisuallyHidden>{text.aiBadgeLabel}</HubVisuallyHidden>
          </span>
        </HubTooltip>
      )}
    </>
  );
}
