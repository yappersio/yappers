import { Tags } from "lucide-react";
import { useId, useState } from "react";

import type { ScopedPermission, ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubPopover } from "../../shared/ui/primitive/HubPopover";

import { setScopedMemberRoleAction } from "./scopedRoleActions";
import { scopedRoleToggleEnabled } from "./scopedRoleModel";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "./scopedSpaceQueryStore";
import { scopedAccountIdPrefix, scopedListPhase } from "./scopedSpaceViewModel";

/**
 * "Manage roles" on one member's row (ADR 0055 plan slice S36b): a popover of
 * the Space's roles as checkboxes, each checked while the member holds the
 * role. Toggling one assigns or unassigns it through
 * `setScopedMemberRoleAction`; the checkbox follows the member row the store
 * holds, so it changes only once the backend confirms and the member list is
 * refetched. One toggle runs at a time, and the popover stays open until it
 * settles so its typed refusal lands in place. `ScopedMemberPanel` renders
 * this only where `canManageScopedMemberRoles` allows it.
 */
export function ScopedMemberRolesControl({
  spaceId,
  member,
  rolesEntry,
  held,
}: {
  spaceId: string;
  member: ScopedSpaceMember;
  rolesEntry: ScopedQueryEntry | null;
  /** The local account's own permissions in this Space. */
  held: readonly ScopedPermission[];
}) {
  const { messages } = useI18n();
  const [pendingRoleId, setPendingRoleId] = useState<string | null>(null);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const label = messages.scopedSpaces.manageRolesLabel(scopedAccountIdPrefix(member.accountId));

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
      pending={pendingRoleId !== null}
      dismissLocked={pendingRoleId !== null}
      onOpenChange={(open) => {
        if (open) setErrorCode(null);
      }}
      trigger={{
        render: (props) => (
          <button
            {...props}
            className="hub-icon-button hub-icon-button-compact scoped-member-roles-trigger"
            aria-label={label}
          >
            <Tags aria-hidden="true" size={14} />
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
 * the member lacks is disabled, with a hint, when it carries a permission
 * `held` lacks -- assigning it would be refused -- and every checkbox is
 * disabled while a toggle runs (`pendingRoleId`); a role the member holds can
 * always be taken off.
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
  const hintIdPrefix = useId();
  const text = messages.scopedSpaces;
  const data = rolesEntry?.kind === "roles" ? rolesEntry : null;
  const roles = data?.roles ?? [];
  const phase = scopedListPhase(rolesEntry, roles.length);

  return (
    <div className="scoped-member-roles-popover">
      <h3>{text.manageRoles}</h3>
      {phase === "loading" && <p role="status">{text.rolesLoading}</p>}
      {phase === "error" && (
        <p className="scoped-member-roles-error" role="alert">
          {text.errorMessage(rolesEntry?.errorCode ?? null)}
        </p>
      )}
      {phase === "empty" && <p className="scoped-member-roles-empty">{text.memberRolesEmpty}</p>}
      {phase === "ready" && data?.status === "error" && (
        <p className="scoped-member-roles-error" role="alert">
          {text.errorMessage(data.errorCode)}
        </p>
      )}
      {phase === "ready" && (
        <ul>
          {roles.map((role, index) => {
            const assigned = member.roleIds.includes(role.roleId);
            const grantable = scopedRoleToggleEnabled(role, assigned, held);
            const hintId = `${hintIdPrefix}-${index}`;
            return (
              <li key={role.roleId} aria-busy={pendingRoleId === role.roleId || undefined}>
                <label
                  className="scoped-member-role-option"
                  data-disabled={grantable ? undefined : "true"}
                >
                  <input
                    type="checkbox"
                    checked={assigned}
                    disabled={!grantable || pendingRoleId !== null}
                    aria-describedby={grantable ? undefined : hintId}
                    onChange={(event) => onToggle(role, event.target.checked)}
                  />
                  <span className="scoped-member-role-name">{role.name}</span>
                  {pendingRoleId === role.roleId && (
                    <span className="scoped-member-role-pending">{text.roleUpdating}</span>
                  )}
                </label>
                {!grantable && (
                  <span id={hintId} className="scoped-member-role-hint">
                    {text.roleNotGrantableHint}
                  </span>
                )}
              </li>
            );
          })}
        </ul>
      )}
      {errorCode !== null && (
        <p className="scoped-member-roles-error" role="alert">
          {text.errorMessage(errorCode)}
        </p>
      )}
    </div>
  );
}
