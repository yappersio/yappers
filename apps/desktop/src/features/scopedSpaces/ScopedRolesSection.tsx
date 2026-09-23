import { Pencil, Plus, Trash2 } from "lucide-react";
import { useState } from "react";

import type { ScopedPermission, ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";

import { ScopedRoleDeleteDialog } from "./ScopedRoleDeleteDialog";
import { ScopedRoleDialog, type ScopedRoleDialogTarget } from "./ScopedRoleDialog";
import { scopedRolePermissionSummary } from "./scopedRoleModel";
import { fetchScopedSpaceRoles } from "./scopedSpaceQueries";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "./scopedSpaceQueryStore";
import { scopedListPhase } from "./scopedSpaceViewModel";

/**
 * The Space settings "Roles" section (ADR 0055 plan slice S36b), shown to an
 * account holding `manage_roles`: every role with its name, a short summary
 * of its permissions and how many members hold it, "Create role" and each
 * role's "Edit" in `ScopedRoleDialog`, and "Delete" behind
 * `ScopedRoleDeleteDialog`'s confirmation naming the role. `entry` is the
 * Space's roles entry, which `ScopedSpacesRoute` fetches while the settings
 * panel is open and every `space` invalidation refetches; `held` is the
 * local account's own permissions, from the Space summary.
 */
export function ScopedRolesSection({
  spaceId,
  entry,
  held,
}: {
  spaceId: string;
  entry: ScopedQueryEntry | null;
  held: readonly ScopedPermission[];
}) {
  const { messages } = useI18n();
  const [dialogTarget, setDialogTarget] = useState<ScopedRoleDialogTarget | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<ScopedRoleSummary | null>(null);
  const data = entry?.kind === "roles" ? entry : null;
  const roles = data?.roles ?? [];
  const phase = scopedListPhase(entry, roles.length);
  const text = messages.scopedSpaces;

  return (
    <section className="scoped-settings-section scoped-roles-section">
      <div className="scoped-roles-section-header">
        <h3>{text.rolesHeading}</h3>
        <HubButton
          type="button"
          variant="secondary"
          size="compact"
          onClick={() => setDialogTarget({ kind: "create" })}
        >
          <Plus aria-hidden="true" size={13} />
          {text.createRole}
        </HubButton>
      </div>

      {phase === "loading" && <p role="status">{text.rolesLoading}</p>}

      {phase === "error" && (
        <div className="scoped-roles-error" role="alert">
          <p>{text.errorMessage(entry?.errorCode ?? null)}</p>
          <HubButton
            type="button"
            variant="quiet"
            size="compact"
            onClick={() => void fetchScopedSpaceRoles(scopedSpaceQueryStore, spaceId)}
          >
            {text.retry}
          </HubButton>
        </div>
      )}

      {phase === "empty" && <p className="scoped-roles-empty">{text.rolesEmpty}</p>}

      {phase === "ready" && data?.status === "error" && (
        <p className="scoped-roles-error" role="alert">
          {text.errorMessage(data.errorCode)}
        </p>
      )}

      {phase === "ready" && (
        <ul className="scoped-roles-list">
          {roles.map((role) => {
            const summary = scopedRolePermissionSummary(role.permissions);
            return (
              <li key={role.roleId}>
                <div className="scoped-role-row-main">
                  <span className="scoped-role-name">{role.name}</span>
                  <span className="scoped-role-member-count">
                    {text.roleMemberCount(role.memberCount)}
                  </span>
                </div>
                <p className="scoped-role-permissions">
                  {text.rolePermissionSummary(
                    summary.named.map((permission) => text.permissionLabel(permission)),
                    summary.more,
                  )}
                </p>
                <div className="scoped-role-actions">
                  <HubButton
                    type="button"
                    variant="quiet"
                    size="compact"
                    aria-label={text.editRoleLabel(role.name)}
                    onClick={() => setDialogTarget({ kind: "edit", role })}
                  >
                    <Pencil aria-hidden="true" size={13} />
                    {text.editRole}
                  </HubButton>
                  <HubButton
                    type="button"
                    variant="danger"
                    size="compact"
                    aria-label={text.deleteRoleLabel(role.name)}
                    onClick={() => setDeleteTarget(role)}
                  >
                    <Trash2 aria-hidden="true" size={13} />
                    {text.deleteRole}
                  </HubButton>
                </div>
              </li>
            );
          })}
        </ul>
      )}

      <ScopedRoleDialog
        spaceId={spaceId}
        target={dialogTarget}
        held={held}
        onClose={() => setDialogTarget(null)}
      />
      <ScopedRoleDeleteDialog
        spaceId={spaceId}
        role={deleteTarget}
        onClose={() => setDeleteTarget(null)}
      />
    </section>
  );
}
