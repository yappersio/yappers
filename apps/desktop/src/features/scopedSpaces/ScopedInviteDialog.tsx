import { useId, useRef } from "react";

import type { AppSnapshot, ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";

import { ScopedInvitePanel } from "./ScopedInvitePanel";
import { ScopedJoinPolicyControls } from "./ScopedJoinPolicyControls";

/**
 * The invite flow (design-system 10.4, 10.5): one dialog for every way into
 * a Space, opened from the Space header's Invite button, the Space menu and
 * the voice stage. First the join link: the Space's policy in words and the
 * link with its copy action, or, under Invite only, what switching to link
 * joining means and one action that switches and creates the link
 * (`ScopedJoinPolicyControls`, invite variant). Then the invite for one
 * person by name (`ScopedInvitePanel`). Shown only to a holder of `invite`.
 * Focus starts on the first section's heading, so the recipient field's
 * list does not open by itself.
 */
export function ScopedInviteDialog({
  spaceId,
  spaceName,
  open,
  onClose,
  canManageJoinPolicy,
  contacts,
  onSnapshot,
}: {
  spaceId: string;
  spaceName: string;
  open: boolean;
  onClose(): void;
  /** The reader may change the join policy (the owner, `manage_space`). */
  canManageJoinPolicy: boolean;
  contacts: readonly ContactSnapshot[];
  onSnapshot(snapshot: AppSnapshot): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const admin = messages.spaceAdmin;
  const linkId = useId();
  const personId = useId();
  const firstHeading = useRef<HTMLHeadingElement>(null);
  return (
    <HubDialog
      open={open}
      onClose={onClose}
      title={text.invitePeople}
      description={admin.inviteDialogDescription(spaceName)}
      size="md"
      closeLabel={text.close}
      initialFocus={firstHeading}
    >
      <section data-scope="space-invite-dialog" data-part="section" aria-labelledby={linkId}>
        <h3
          ref={firstHeading}
          id={linkId}
          tabIndex={-1}
          data-scope="space-invite-dialog"
          data-part="heading"
          data-type="section-label"
        >
          {admin.inviteLinkSection}
        </h3>
        <ScopedJoinPolicyControls spaceId={spaceId} variant="invite" canManage={canManageJoinPolicy} />
      </section>
      <section data-scope="space-invite-dialog" data-part="section" aria-labelledby={personId}>
        <h3 id={personId} data-scope="space-invite-dialog" data-part="heading" data-type="section-label">
          {admin.inviteByNameSection}
        </h3>
        <ScopedInvitePanel spaceId={spaceId} contacts={contacts} onSnapshot={onSnapshot} />
      </section>
    </HubDialog>
  );
}
