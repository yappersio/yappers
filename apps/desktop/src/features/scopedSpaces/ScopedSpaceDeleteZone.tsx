import { useId } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";

import { useScopedSpaceDelete, type ScopedSpaceDeleteGuard } from "./scopedSpaceDelete";

/**
 * "Delete this Space", at the foot of the Space settings and for the owner
 * only (test round 1, T29a; decision, 2026-09-29: "as Discord does"). The button
 * asks first (`scopedSpaceDelete.ts`): what it does and that it cannot be
 * undone, the Space's exact name typed, and -- once T30 lands -- the app
 * password, through `guard`. The Space itself then leaves the list, and the
 * route takes the reader off it.
 */
export function ScopedSpaceDeleteZone({
  spaceId,
  spaceName,
  guard,
}: {
  spaceId: string;
  spaceName: string;
  guard?: ScopedSpaceDeleteGuard;
}) {
  const { messages } = useI18n();
  const manage = messages.spaceManage;
  const headingId = useId();
  const start = useScopedSpaceDelete({ spaceId, name: spaceName }, guard);
  return (
    <section data-scope="space-settings" data-part="danger-zone" aria-labelledby={headingId}
      className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-danger-zone"
    >
      <div data-scope="space-settings" data-part="setting"
        className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting"
      >
        <span data-scope="space-settings" data-part="setting-text"
          className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting-text"
        >
          <b id={headingId}>{manage.deleteSpaceHeading}</b>
          <span>{manage.deleteSpaceHint}</span>
        </span>
        <HubButton type="button" variant="danger" size="sm" onClick={start}>
          {manage.deleteSpaceButton}
        </HubButton>
      </div>
    </section>
  );
}
