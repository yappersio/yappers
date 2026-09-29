import { Crown, FolderTree, History, ImageIcon, Inbox, LogIn, ShieldCheck } from "lucide-react";
import { useState, type ReactNode } from "react";

import type { ScopedPermission } from "../../bridge/scopedRolesBridge";
import type {
  ScopedCategorySummary,
  ScopedChannelSummary,
  ScopedSpaceAvatarSummary,
} from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubAccordion, type HubAccordionItem } from "../../shared/ui/primitive/HubAccordion";
import { HubButton } from "../../shared/ui/primitive/HubButton";

import { ScopedCategoryManagerDialog } from "./ScopedCategoryManagerDialog";
import { ScopedHistoryPolicyControls } from "./ScopedHistoryPolicyControls";
import { ScopedJoinPolicyControls } from "./ScopedJoinPolicyControls";
import { ScopedJoinRequestsList } from "./ScopedJoinRequestsList";
import { ScopedSpaceMembersSection } from "./ScopedOwnershipTransfer";
import { ScopedRolesSection } from "./ScopedRolesSection";
import { ScopedSpaceAvatarEditor } from "./ScopedSpaceAvatarEditor";
import { SpaceBackdropDialog } from "./SpaceBackdropDialog";
import type { ScopedQueryEntry } from "./scopedSpaceQueryStore";

export type SpaceSettingsSectionId =
  | "space"
  | "categories"
  | "joining"
  | "requests"
  | "history"
  | "roles"
  | "members";

/**
 * The Space settings sections an account may open, in order (pure,
 * design-system 10.5; the gating of ADR 0055 plan slices S7b2c, S35d and
 * S36b): the owner's Space (avatar, backdrop), Categories and Joining; Join
 * requests for the owner or an `invite` holder (the backend asks for
 * `invite` to list, approve or deny them); History for the owner or a
 * `manage_space` holder; Roles for a `manage_roles` holder; Members (who owns
 * the Space, and the owner's transfer, S38) for everyone. Anyone else sees
 * Space's device-local backdrop and Members.
 */
export function spaceSettingsSections(isOwner: boolean, permissions: readonly ScopedPermission[]): SpaceSettingsSectionId[] {
  const sections: SpaceSettingsSectionId[] = ["space"];
  if (isOwner) sections.push("categories", "joining");
  if (isOwner || permissions.includes("invite")) sections.push("requests");
  if (isOwner || permissions.includes("manage_space")) sections.push("history");
  if (permissions.includes("manage_roles")) sections.push("roles");
  sections.push("members");
  return sections;
}

/**
 * Whether Space settings has anything for the account beyond the backdrop and
 * Members everyone sees (pure): the owner, or a holder of `invite`,
 * `manage_space` or `manage_roles`. Derived from the sections themselves, so
 * the Space menu never offers less than the sections allow.
 */
export function canOpenSpaceSettings(
  isOwner: boolean,
  permissions: readonly ScopedPermission[],
): boolean {
  const beyondEveryone = (id: SpaceSettingsSectionId) => id !== "space" && id !== "members";
  return spaceSettingsSections(isOwner, permissions).some(beyondEveryone);
}

const SECTION_ICONS: Record<SpaceSettingsSectionId, ReactNode> = {
  space: <ImageIcon aria-hidden="true" size={16} />,
  categories: <FolderTree aria-hidden="true" size={16} />,
  joining: <LogIn aria-hidden="true" size={16} />,
  requests: <Inbox aria-hidden="true" size={16} />,
  history: <History aria-hidden="true" size={16} />,
  roles: <ShieldCheck aria-hidden="true" size={16} />,
  members: <Crown aria-hidden="true" size={16} />,
};

/**
 * Space settings' sections as accordion groups (design-system 10.5), any
 * number open at once, Space open first: the avatar editor and the
 * device-local backdrop; "Manage categories" opening the category manager;
 * the join policy cards and the join link; the pending join requests; the
 * history switch; the roles with their dialogs; the owner and the ownership
 * transfer.
 */
export function ScopedSpaceSettingsSections({
  spaceId,
  spaceName,
  avatar,
  ownerAccountId,
  isOwner,
  permissions,
  channels,
  categories,
  requestsEntry,
  rolesEntry,
  membersEntry,
}: {
  spaceId: string;
  spaceName: string;
  avatar: ScopedSpaceAvatarSummary | null;
  ownerAccountId: string | null;
  isOwner: boolean;
  permissions: readonly ScopedPermission[];
  channels: readonly ScopedChannelSummary[];
  categories: readonly ScopedCategorySummary[];
  requestsEntry: ScopedQueryEntry | null;
  rolesEntry: ScopedQueryEntry | null;
  membersEntry: ScopedQueryEntry | null;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const admin = messages.spaceAdmin;
  const [open, setOpen] = useState<readonly string[]>(["space"]);
  const [categoriesOpen, setCategoriesOpen] = useState(false);
  const [backdropOpen, setBackdropOpen] = useState(false);

  const content: Record<SpaceSettingsSectionId, ReactNode> = {
    space: (
      <div data-scope="space-settings" data-part="section-body">
        {isOwner && <ScopedSpaceAvatarEditor spaceId={spaceId} spaceName={spaceName} avatar={avatar} />}
        <div data-scope="space-settings" data-part="setting">
          <span data-scope="space-settings" data-part="setting-text">
            <b>{admin.backdropLabel}</b>
            <span>{admin.backdropHint}</span>
          </span>
          <HubButton type="button" variant="secondary" size="sm" onClick={() => setBackdropOpen(true)}>
            {text.changeBackdrop}
          </HubButton>
        </div>
      </div>
    ),
    categories: (
      <div data-scope="space-settings" data-part="section-body">
        <div data-scope="space-settings" data-part="setting">
          <span data-scope="space-settings" data-part="setting-text">
            <span>{admin.categoriesCount(categories.length)}</span>
          </span>
          <HubButton type="button" variant="secondary" size="sm" onClick={() => setCategoriesOpen(true)}>
            {text.manageCategories}
          </HubButton>
        </div>
      </div>
    ),
    joining: <ScopedJoinPolicyControls spaceId={spaceId} />,
    requests: <ScopedJoinRequestsList spaceId={spaceId} entry={requestsEntry} />,
    history: <ScopedHistoryPolicyControls spaceId={spaceId} isOwner={isOwner} permissions={permissions} />,
    roles: <ScopedRolesSection spaceId={spaceId} entry={rolesEntry} held={permissions} />,
    members: (
      <ScopedSpaceMembersSection
        spaceId={spaceId}
        spaceName={spaceName}
        ownerAccountId={ownerAccountId}
        isOwner={isOwner}
        membersEntry={membersEntry}
      />
    ),
  };

  const items: HubAccordionItem[] = spaceSettingsSections(isOwner, permissions).map((id) => ({
    id,
    trigger: (
      <span data-scope="space-settings" data-part="section-trigger">
        {SECTION_ICONS[id]}
        {admin.sectionTitles[id]}
      </span>
    ),
    content: content[id],
    heavy: id === "roles" || id === "requests",
  }));

  return (
    <>
      <HubAccordion mode="multiple" items={items} value={open} onValueChange={setOpen} />
      {isOwner && (
        <ScopedCategoryManagerDialog
          spaceId={spaceId}
          categories={categories}
          channels={channels}
          open={categoriesOpen}
          onClose={() => setCategoriesOpen(false)}
        />
      )}
      <SpaceBackdropDialog spaceId={spaceId} spaceName={spaceName} open={backdropOpen} onClose={() => setBackdropOpen(false)} />
    </>
  );
}
