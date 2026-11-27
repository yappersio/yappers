import { useI18n } from "../../i18n/I18nProvider";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";

import { timeoutLeftParts } from "./scopedModerationPackModel";
import { useTimeoutClock } from "./useTimeoutClock";

/** A member's running timeout beside their name, with the time left; gone once it ends. The count-down shares one clock (`useTimeoutClock`). */
export function ScopedTimeoutBadge({ untilMs }: { untilMs: number }) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const active = untilMs > Date.now();
  const now = useTimeoutClock(active);
  const left = active ? timeoutLeftParts(untilMs - now) : null;
  if (left === null) return null;
  const label = text.timedOutBadge(text.timeoutLeft(left));
  return (
    <>
      <HubBadge kind="label" tone="warning" size="xs" value={label} />
      <HubVisuallyHidden>{label}</HubVisuallyHidden>
    </>
  );
}
