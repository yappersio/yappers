import { Settings } from "lucide-react";
import { useState } from "react";

import type { ScopedPermission } from "../../bridge/scopedRolesBridge";
import type {
  ScopedCategorySummary,
  ScopedChannelSummary,
  ScopedSpaceAvatarSummary,
} from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { CloseIcon } from "../../shared/ui/icons/HubIcons";
import { SolidSurface } from "../../shared/ui/material/Surfaces";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";

import { ScopedCategoryManagerDialog } from "./ScopedCategoryManagerDialog";
import { ScopedHistoryPolicyControls } from "./ScopedHistoryPolicyControls";
import { ScopedJoinPolicyControls } from "./ScopedJoinPolicyControls";
import { ScopedJoinRequestsList } from "./ScopedJoinRequestsList";
import { ScopedRolesSection } from "./ScopedRolesSection";
import { ScopedSpaceAvatarEditor } from "./ScopedSpaceAvatarEditor";
import type { ScopedQueryEntry } from "./scopedSpaceQueryStore";

/**
 * The Space settings surface (ADR 0055 plan slice S7b2c, brief items 3-5):
 * for the owner, the avatar editor, category management (via a nested
 * dialog), join policy and the join link, and the pending-requests
 * inspector -- one toggled `<aside>` owned by the route, the same
 * non-Utility-Layer local pattern `ScopedMemberPanel.tsx` uses, so opening
 * this and opening the member panel replace each other in one place
 * instead of stacking two independent rails. ADR 0055 plan slice S36b adds
 * the Roles section for an account holding `manage_roles` -- the owner, an
 * Admin, or a member one of whose roles carries it -- which is also what
 * opens this panel to anyone but the owner; the owner's own sections stay
 * the owner's. ADR 0055 plan slice S35d (owner decision 55) adds the history
 * policy toggle for the owner or a `manage_space` holder -- rendered
 * unconditionally here since `ScopedHistoryPolicyControls` itself decides
 * whether that account may see it.
 */
export function ScopedSpaceSettingsPanel({
  spaceId,
  spaceName,
  avatar,
  isOwner,
  permissions,
  channels,
  categories,
  requestsEntry,
  rolesEntry,
  onClose,
}: {
  spaceId: string;
  spaceName: string;
  avatar: ScopedSpaceAvatarSummary | null;
  isOwner: boolean;
  /** The local account's own permissions in this Space. */
  permissions: readonly ScopedPermission[];
  channels: readonly ScopedChannelSummary[];
  categories: readonly ScopedCategorySummary[];
  requestsEntry: ScopedQueryEntry | null;
  rolesEntry: ScopedQueryEntry | null;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const [categoryDialogOpen, setCategoryDialogOpen] = useState(false);
  const canManageRoles = permissions.includes("manage_roles");

  return (
    <SolidSurface
      as="aside"
      className="scoped-space-settings-panel"
      aria-label={messages.scopedSpaces.settingsPanelTitle}
    >
      <header className="scoped-side-panel-header">
        <h2>
          <Settings aria-hidden="true" size={16} />
          {messages.scopedSpaces.settingsPanelTitle}
        </h2>
        <HubIconButton label={messages.scopedSpaces.closePanel} size="compact" onClick={onClose}>
          <CloseIcon aria-hidden="true" size={15} />
        </HubIconButton>
      </header>

      {isOwner && (
        <>
          <ScopedSpaceAvatarEditor spaceId={spaceId} spaceName={spaceName} avatar={avatar} />

          <section className="scoped-settings-section">
            <h3>{messages.scopedSpaces.categoriesHeading}</h3>
            <HubButton
              type="button"
              variant="secondary"
              size="compact"
              onClick={() => setCategoryDialogOpen(true)}
            >
              {messages.scopedSpaces.manageCategories}
            </HubButton>
          </section>

          <section className="scoped-settings-section">
            <ScopedJoinPolicyControls spaceId={spaceId} />
          </section>

          <section className="scoped-settings-section">
            <ScopedJoinRequestsList spaceId={spaceId} entry={requestsEntry} />
          </section>
        </>
      )}

      <ScopedHistoryPolicyControls spaceId={spaceId} isOwner={isOwner} permissions={permissions} />

      {canManageRoles && (
        <ScopedRolesSection spaceId={spaceId} entry={rolesEntry} held={permissions} />
      )}

      {isOwner && (
        <ScopedCategoryManagerDialog
          spaceId={spaceId}
          categories={categories}
          channels={channels}
          open={categoryDialogOpen}
          onClose={() => setCategoryDialogOpen(false)}
        />
      )}
    </SolidSurface>
  );
}
