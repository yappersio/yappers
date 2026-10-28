import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import type { InboxTitleParts } from "./inboxRegistry";

export function InboxTitle({ parts }: { parts: InboxTitleParts }) {
  return (
    <HubTooltip kind="truncation" content={parts.text}>
      <span className="inbox-title" data-truncate="" data-user-text="">
        {parts.before}{parts.actor && <strong>{parts.actor}</strong>}{parts.after}
      </span>
    </HubTooltip>
  );
}
