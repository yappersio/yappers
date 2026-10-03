import { anatomyProps } from "../../shared/ui/anatomy";
import { Tags } from "lucide-react";
import { useState } from "react";

import type { ScopedPermission, ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubCheckbox } from "../../shared/ui/primitive/HubCheckbox";
import { HubPopover } from "../../shared/ui/primitive/HubPopover";

import { ScopedRoleLabel } from "./ScopedRoleName";
import { setScopedMemberRoleAction } from "./scopedRoleActions";
import { scopedRoleToggleEnabled } from "./scopedRoleModel";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "./scopedSpaceQueryStore";
import { scopedListPhase } from "./scopedSpaceViewModel";

/** Every held role in live rank order, without assignment controls. */
export function ScopedMemberHeldRoles({ roles }: { roles: readonly ScopedRoleSummary[] }) {
  return (
    <ul data-scope="space-member-roles" data-part="list" className="hub-has-scope hub-scope-space-member-roles hub-has-part hub-part-list">
      {roles.map((role) => (
        <li key={role.roleId} data-scope="space-member-roles" data-part="item" className="hub-has-scope hub-scope-space-member-roles hub-has-part hub-part-item">
          <ScopedRoleLabel role={role} />
        </li>
      ))}
    </ul>
  );
}

/**
 * "Manage roles" on one member's row (design-system 10.4, ADR 0055 plan
 * slice S36b): a popover of the Space's roles as checkboxes, each checked
 * while the member holds the role. Toggling one assigns or unassigns it
 * through `setScopedMemberRoleAction`; the checkbox follows the member row
 * the store holds, so it changes only once the backend confirms and the
 * member list is refetched. One toggle runs at a time; the popover cannot be
 * dismissed until it settles, so its typed refusal lands in place. The
 * members panel renders this only where `canManageScopedMemberRoles` allows
 * it; `name` is the member as the panel names them, and `tabIndex` keeps the
 * trigger in the list's roving focus.
 */
export function ScopedMemberRolesControl({
  spaceId,
  member,
  name,
  rolesEntry,
  held,
  tabIndex,
}: {
  spaceId: string;
  member: ScopedSpaceMember;
  name: string;
  rolesEntry: ScopedQueryEntry | null;
  /** The local account's own permissions in this Space. */
  held: readonly ScopedPermission[];
  tabIndex: number;
}) {
  const { messages } = useI18n();
  const [pendingRoleId, setPendingRoleId] = useState<string | null>(null);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const label = messages.scopedSpaces.manageRolesLabel(name);

  async function toggle(role: ScopedRoleSummary, assign: boolean) {
    if (pendingRoleId !== null) return;
    setPendingRoleId(role.roleId);
    setErrorCode(null);
    const result = await setScopedMemberRoleAction(
      scopedSpaceQueryStore,
      spaceId,
      role.roleId,
      member.accountId,
      assign,
    );
    setPendingRoleId(null);
    if (!result.ok) setErrorCode(result.errorCode);
  }

  return (
    <HubPopover
      label={label}
      title={messages.scopedSpaces.manageRoles}
      size="sm"
      pending={pendingRoleId !== null}
      dismissLocked={pendingRoleId !== null}
      onOpenChange={(open) => {
        if (open) setErrorCode(null);
      }}
      trigger={{
        render: (props) => (
          <button
            {...anatomyProps("button", {
...(props),
"tabIndex": tabIndex,
"className": "hub-icon-button",
"data-scope": "icon-button",
"data-part": "root",
"data-size": "sm",
"data-tone": "neutral",
"data-member-part": "roles",
"aria-label": label
})}
          >
            <span data-scope="icon-button" data-part="icon" aria-hidden="true" className="hub-has-scope hub-scope-icon-button hub-has-part hub-part-icon">
              <Tags size={15} />
            </span>
          </button>
        ),
      }}
      renderContent={() => (
        <ScopedMemberRolesList
          member={member}
          rolesEntry={rolesEntry}
          held={held}
          pendingRoleId={pendingRoleId}
          errorCode={errorCode}
          onToggle={(role, assign) => void toggle(role, assign)}
        />
      )}
    />
  );
}

/**
 * The popover's own content, presentational so it renders without the
 * popover: every role as a checkbox checked while `member` holds it. A role
 * the member lacks is disabled, with the reason, when it carries a
 * permission `held` lacks (assigning it would be refused); every checkbox is
 * disabled while a toggle runs, and the running one shows "Saving"; a role
 * the member holds can always be taken off. Loading, the roles' own error,
 * none to give ("Create roles in Space settings") and the refusal line.
 */
export function ScopedMemberRolesList({
  member,
  rolesEntry,
  held,
  pendingRoleId,
  errorCode,
  onToggle,
}: {
  member: ScopedSpaceMember;
  rolesEntry: ScopedQueryEntry | null;
  held: readonly ScopedPermission[];
  pendingRoleId: string | null;
  errorCode: string | null;
  onToggle(role: ScopedRoleSummary, assign: boolean): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const data = rolesEntry?.kind === "roles" ? rolesEntry : null;
  const roles = data?.roles ?? [];
  const phase = scopedListPhase(rolesEntry, roles.length);

  return (
    <div data-scope="space-member-roles" data-part="root" className="hub-has-scope hub-scope-space-member-roles hub-has-part hub-part-root">
      {phase === "loading" && (
        <p data-scope="space-member-roles" data-part="status" role="status" className="hub-has-scope hub-scope-space-member-roles hub-has-part hub-part-status">
          {text.rolesLoading}
        </p>
      )}
      {phase === "error" && (
        <p data-scope="space-member-roles" data-part="error" role="alert" className="hub-has-scope hub-scope-space-member-roles hub-has-part hub-part-error">
          {text.errorMessage(rolesEntry?.errorCode ?? null)}
        </p>
      )}
      {phase === "empty" && (
        <p data-scope="space-member-roles" data-part="status" className="hub-has-scope hub-scope-space-member-roles hub-has-part hub-part-status">
          {text.memberRolesEmpty}
        </p>
      )}
      {phase === "ready" && data?.status === "error" && (
        <p data-scope="space-member-roles" data-part="error" role="alert" className="hub-has-scope hub-scope-space-member-roles hub-has-part hub-part-error">
          {text.errorMessage(data.errorCode)}
        </p>
      )}
      {phase === "ready" && (
        <ul data-scope="space-member-roles" data-part="list" className="hub-has-scope hub-scope-space-member-roles hub-has-part hub-part-list">
          {roles.map((role) => {
            const assigned = member.roleIds.includes(role.roleId);
            const grantable = scopedRoleToggleEnabled(role, assigned, held);
            const pending = pendingRoleId === role.roleId;
            return (
              <li
                key={role.roleId}
                data-scope="space-member-roles"
                data-part="item"
                data-disabled={grantable ? undefined : "true"}
                aria-busy={pending || undefined} className="hub-has-scope hub-scope-space-member-roles hub-has-part hub-part-item"
              >
                <HubCheckbox
                  checked={assigned}
                  disabled={!grantable || (pendingRoleId !== null && !pending)}
                  busy={pending}
                  label={<ScopedRoleLabel role={role} />}
                  description={
                    pending ? text.roleUpdating : grantable ? undefined : text.roleNotGrantableHint
                  }
                  onCheckedChange={(checked) => onToggle(role, checked)}
                />
              </li>
            );
          })}
        </ul>
      )}
      <p data-scope="space-member-roles" data-part="feedback" role={errorCode !== null ? "alert" : undefined} className="hub-has-scope hub-scope-space-member-roles hub-has-part hub-part-feedback">
        {errorCode !== null ? text.errorMessage(errorCode) : null}
      </p>
    </div>
  );
}
