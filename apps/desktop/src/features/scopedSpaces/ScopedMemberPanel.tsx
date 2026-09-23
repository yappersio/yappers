import {
  Ban,
  Crown,
  Laptop,
  LogOut,
  MoreHorizontal,
  ShieldCheck,
  ShieldMinus,
  ShieldPlus,
  UserMinus,
  UsersRound,
} from "lucide-react";
import { useState } from "react";

import type { AppSnapshot, ContactSnapshot } from "../../bridge/backend";
import type { ScopedSpaceModeration } from "../../bridge/scopedModerationBridge";
import type { ScopedPermission } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { CloseIcon } from "../../shared/ui/icons/HubIcons";
import { SolidSurface } from "../../shared/ui/material/Surfaces";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubMenu, type HubMenuItem } from "../../shared/ui/primitive/HubMenu";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";

import { ScopedBannedList } from "./ScopedBannedList";
import { ScopedInvitePanel } from "./ScopedInvitePanel";
import { ScopedMemberRolesControl } from "./ScopedMemberRolesControl";
import { ScopedModerationDialog } from "./ScopedModerationDialog";
import type { ScopedModerationTarget } from "./scopedModerationActions";
import {
  canManageScopedMemberRoles,
  scopedMemberMenuActions,
  scopedMemberRoles,
  type ScopedLocalStanding,
} from "./scopedRoleModel";
import { fetchScopedSpaceMembers } from "./scopedSpaceQueries";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "./scopedSpaceQueryStore";
import { scopedAccountIdPrefix, scopedListPhase } from "./scopedSpaceViewModel";

/**
 * The selected Space's member list, opened like the legacy member rail --
 * a toggled `<aside>` owned by the route, not a global Utility Layer
 * inspector (ADR 0055 plan slice S7b2c, brief item 1). Owner and local
 * account are marked from the member row's own `isOwner`/`isLocal` fields;
 * for the owner, the targeted-invite surface (brief item 2) renders below
 * the list.
 *
 * ADR 0055 plan slice S36a adds moderation, driven by `moderationEntry`, the
 * local account's standing the route fetches beside the member list: another
 * member's row -- never the owner's -- gets a menu to remove or ban them when
 * that standing allows either, the local account's own row offers "Leave
 * Space" to anyone but the owner, and an account that may unban sees the
 * "Banned" section. Each removal runs behind `ScopedModerationDialog`'s
 * confirmation. Until the standing is known, no row offers anything.
 *
 * ADR 0055 plan slice S36b adds roles and the Admin class: every row shows
 * an Admin badge and the roles the member holds (named from `rolesEntry`),
 * an account holding `manage_roles` gets "Manage roles" on every row but its
 * own, the owner's and an Admin's, and the owner's menu on every other row
 * gains "Make Admin" or "Remove Admin", behind the same confirmation. Kick
 * and ban are offered on an Admin's row to the owner only. `permissions` is
 * the local account's own, from the Space summary, which "Manage roles"
 * follows without waiting for the standing; the menu still waits for it.
 */
export function ScopedMemberPanel({
  spaceId,
  isOwner,
  permissions,
  entry,
  moderationEntry,
  rolesEntry,
  contacts,
  onSnapshot,
  onClose,
}: {
  spaceId: string;
  isOwner: boolean;
  permissions: readonly ScopedPermission[];
  entry: ScopedQueryEntry | null;
  moderationEntry: ScopedQueryEntry | null;
  rolesEntry: ScopedQueryEntry | null;
  contacts: readonly ContactSnapshot[];
  onSnapshot(snapshot: AppSnapshot): void;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const [moderationTarget, setModerationTarget] = useState<ScopedModerationTarget | null>(null);
  const data = entry?.kind === "members" ? entry : null;
  const members = data?.members ?? [];
  const phase = scopedListPhase(entry, members.length);
  const moderationData = moderationEntry?.kind === "moderation" ? moderationEntry : null;
  const moderation = moderationData?.moderation ?? null;
  const roles = rolesEntry?.kind === "roles" ? rolesEntry.roles : [];
  const standing: ScopedLocalStanding = { isOwner, permissions };

  return (
    <SolidSurface
      as="aside"
      className="scoped-member-panel"
      aria-label={messages.scopedSpaces.memberPanelTitle}
    >
      <header className="scoped-side-panel-header">
        <h2>
          <UsersRound aria-hidden="true" size={16} />
          {messages.scopedSpaces.memberPanelTitle}
        </h2>
        <HubIconButton label={messages.scopedSpaces.closePanel} size="compact" onClick={onClose}>
          <CloseIcon aria-hidden="true" size={15} />
        </HubIconButton>
      </header>

      {phase === "loading" && (
        <div role="status" aria-label={messages.scopedSpaces.memberPanelLoading}>
          <HubSkeleton shape="line" width="medium" />
          <HubSkeleton shape="line" width="short" />
        </div>
      )}

      {phase === "error" && (
        <HubEmptyState
          title={messages.scopedSpaces.memberPanelErrorTitle}
          description={messages.scopedSpaces.errorMessage(entry?.errorCode ?? null)}
        >
          <HubIconButton
            label={messages.scopedSpaces.retry}
            size="compact"
            onClick={() => void fetchScopedSpaceMembers(scopedSpaceQueryStore, spaceId)}
          >
            <UsersRound aria-hidden="true" size={15} />
          </HubIconButton>
        </HubEmptyState>
      )}

      {phase === "empty" && (
        <HubEmptyState description={messages.scopedSpaces.memberPanelEmpty} />
      )}

      {phase === "ready" && (
        <ul className="scoped-member-list">
          {members.map((member) => {
            const memberRoles = scopedMemberRoles(member, roles);
            return (
              <li key={member.accountId}>
                <span className="scoped-member-identity">
                  {scopedAccountIdPrefix(member.accountId)}
                </span>
                <span className="scoped-member-badges">
                  {member.isOwner && (
                    <span className="scoped-member-badge scoped-member-badge-owner">
                      <Crown aria-hidden="true" size={12} />
                      {messages.scopedSpaces.ownerBadge}
                    </span>
                  )}
                  {member.isAdmin && (
                    <span className="scoped-member-badge scoped-member-badge-admin">
                      <ShieldCheck aria-hidden="true" size={12} />
                      {messages.scopedSpaces.adminBadge}
                    </span>
                  )}
                  {member.isLocal && (
                    <span className="scoped-member-badge scoped-member-badge-local">
                      <Laptop aria-hidden="true" size={12} />
                      {messages.scopedSpaces.localAccountBadge}
                    </span>
                  )}
                </span>
                {canManageScopedMemberRoles(standing, member) && (
                  <ScopedMemberRolesControl
                    spaceId={spaceId}
                    member={member}
                    rolesEntry={rolesEntry}
                    held={permissions}
                  />
                )}
                <ScopedMemberActions
                  member={member}
                  moderation={moderation}
                  standing={standing}
                  onChoose={setModerationTarget}
                />
                {memberRoles.length > 0 && (
                  <span
                    className="scoped-member-roles"
                    role="list"
                    aria-label={messages.scopedSpaces.memberRolesLabel(
                      scopedAccountIdPrefix(member.accountId),
                    )}
                  >
                    {memberRoles.map((role) => (
                      <span
                        key={role.roleId}
                        role="listitem"
                        className="scoped-member-badge scoped-member-badge-role"
                      >
                        {role.name}
                      </span>
                    ))}
                  </span>
                )}
              </li>
            );
          })}
        </ul>
      )}

      {phase === "ready" && moderationData?.status === "error" && (
        <p className="scoped-member-moderation-error" role="alert">
          {messages.scopedSpaces.errorMessage(moderationData.errorCode)}
        </p>
      )}

      {moderation !== null && moderation.canUnban && (
        <ScopedBannedList spaceId={spaceId} bans={moderation.bans} />
      )}

      {isOwner && (
        <ScopedInvitePanel spaceId={spaceId} contacts={contacts} onSnapshot={onSnapshot} />
      )}

      <ScopedModerationDialog
        spaceId={spaceId}
        target={moderationTarget}
        onClose={() => setModerationTarget(null)}
      />
    </SolidSurface>
  );
}

/** One member row's moderation control: "Leave Space" on the local account's own row, and on another member's a menu of `scopedMemberMenuActions` -- remove and ban where the local account's standing allows them and the row is no Admin's but to the owner, and (S36b) "Make Admin" or "Remove Admin" to the owner -- and nothing on the owner's row or before the local account's standing is known. */
function ScopedMemberActions({
  member,
  moderation,
  standing,
  onChoose,
}: {
  member: ScopedSpaceMember;
  moderation: ScopedSpaceModeration | null;
  standing: ScopedLocalStanding;
  onChoose(target: ScopedModerationTarget): void;
}) {
  const { messages } = useI18n();
  if (moderation === null || member.isOwner) return null;

  if (member.isLocal) {
    if (!moderation.canLeave) return null;
    return (
      <HubButton
        type="button"
        variant="quiet"
        size="compact"
        className="scoped-member-leave"
        onClick={() => onChoose({ kind: "leave" })}
      >
        <LogOut aria-hidden="true" size={13} />
        {messages.scopedSpaces.leaveSpace}
      </HubButton>
    );
  }

  const accountId = member.accountId;
  const items: HubMenuItem[] = scopedMemberMenuActions(standing, moderation, member).map(
    (action): HubMenuItem => {
      switch (action) {
        case "kick":
          return {
            id: action,
            label: messages.scopedSpaces.removeMember,
            icon: <UserMinus aria-hidden="true" size={15} />,
            onSelect: () => onChoose({ kind: "kick", accountId }),
          };
        case "ban":
          return {
            id: action,
            label: messages.scopedSpaces.banMember,
            icon: <Ban aria-hidden="true" size={15} />,
            onSelect: () => onChoose({ kind: "ban", accountId }),
          };
        case "appointAdmin":
          return {
            id: action,
            label: messages.scopedSpaces.makeAdmin,
            icon: <ShieldPlus aria-hidden="true" size={15} />,
            onSelect: () => onChoose({ kind: "appointAdmin", accountId }),
          };
        case "removeAdmin":
          return {
            id: action,
            label: messages.scopedSpaces.removeAdmin,
            icon: <ShieldMinus aria-hidden="true" size={15} />,
            onSelect: () => onChoose({ kind: "removeAdmin", accountId }),
          };
      }
    },
  );
  if (items.length === 0) return null;
  return (
    <HubMenu
      label={messages.scopedSpaces.memberActions(scopedAccountIdPrefix(member.accountId))}
      items={items}
      trigger={{
        kind: "icon",
        icon: <MoreHorizontal aria-hidden="true" size={14} />,
        size: "compact",
      }}
    />
  );
}
