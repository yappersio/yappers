import { Pencil, Plus, Trash2 } from "lucide-react";
import { useState } from "react";

import type { ScopedPermission } from "../../bridge/scopedRolesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";

import { useScopedRoleDelete } from "./ScopedRoleDeleteDialog";
import { ScopedRoleDialog, type ScopedRoleDialogTarget } from "./ScopedRoleDialog";
import { ScopedRoleLabel } from "./ScopedRoleName";
import { scopedRolePermissionSummary } from "./scopedRoleModel";
import { fetchScopedSpaceRoles } from "./scopedSpaceQueries";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "./scopedSpaceQueryStore";
import { scopedListPhase } from "./scopedSpaceViewModel";

/**
 * Space settings' Roles (design-system 10.5, ADR 0055 plan slice S36b), for
 * an account holding `manage_roles`: Create role, then each role with its
 * name, how many members hold it and a short summary of its permissions
 * ("Send messages, Speak +3 more"), Edit in `ScopedRoleDialog` and Delete
 * behind its confirmation (`useScopedRoleDelete`). `entry` is the Space's
 * roles entry, which every `space` invalidation refetches; `held` is the
 * local account's own permissions.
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
  const text = messages.scopedSpaces;
  const [dialogTarget, setDialogTarget] = useState<ScopedRoleDialogTarget | null>(null);
  const deleteRole = useScopedRoleDelete(spaceId);
  const data = entry?.kind === "roles" ? entry : null;
  const roles = data?.roles ?? [];
  const phase = scopedListPhase(entry, roles.length);

  return (
    <div data-scope="space-roles" data-part="root"
      className="hub-empty-body hub-has-scope hub-scope-space-roles hub-has-part hub-part-root"
    >
      <div data-scope="space-roles" data-part="toolbar"
        className="hub-has-scope hub-scope-space-roles hub-has-part hub-part-toolbar"
      >
        <HubButton type="button" variant="secondary" size="sm" onClick={() => setDialogTarget({ kind: "create" })}>
          <Plus aria-hidden="true" size={14} />
          {text.createRole}
        </HubButton>
      </div>

      {phase === "loading" && (
        <div data-scope="space-roles" data-part="loading" role="status" aria-label={text.rolesLoading}
          className="hub-has-scope hub-scope-space-roles hub-has-part hub-part-loading"
        >
          <HubSkeleton shape="line" width="medium" />
          <HubSkeleton shape="line" width="long" />
        </div>
      )}

      {phase === "error" && (
        <HubEmptyState
          kind="error"
          description={text.errorMessage(entry?.errorCode ?? null)}
          actions={
            <HubButton
              type="button"
              variant="secondary"
              size="sm"
              onClick={() => void fetchScopedSpaceRoles(scopedSpaceQueryStore, spaceId)}
            >
              {text.retry}
            </HubButton>
          }
        />
      )}

      {phase === "empty" && <HubEmptyState description={text.rolesEmpty} />}

      {phase === "ready" && data?.status === "error" && (
        <p data-scope="space-roles" data-part="message" role="alert"
          className="hub-has-scope hub-scope-space-roles hub-has-part hub-part-message"
        >
          {text.errorMessage(data.errorCode)}
        </p>
      )}

      {phase === "ready" && (
        <ul data-scope="space-roles" data-part="list"
          className="hub-has-scope hub-scope-space-roles hub-has-part hub-part-list"
        >
          {roles.map((role) => {
            const summary = scopedRolePermissionSummary(role.permissions);
            return (
              <li key={role.roleId} data-scope="space-roles" data-part="row"
                className="hub-has-scope hub-scope-space-roles hub-has-part hub-part-row"
              >
                <span data-scope="space-roles" data-part="text"
                  className="hub-has-scope hub-scope-space-roles hub-has-part hub-part-text"
                >
                  <span data-scope="space-roles" data-part="name"
                    className="hub-has-scope hub-scope-space-roles hub-has-part hub-part-name"
                  >
                    <b>
                      <ScopedRoleLabel role={role} />
                    </b>
                    <span data-scope="space-roles" data-part="count" data-numeric=""
                      className="hub-has-scope hub-scope-space-roles hub-has-part hub-part-count"
                    >
                      {text.roleMemberCount(role.memberCount)}
                    </span>
                    {role.hoist && (
                      <span data-scope="space-roles" data-part="count"
                        className="hub-has-scope hub-scope-space-roles hub-has-part hub-part-count"
                      >
                        {messages.roleLooks.hoistedTag}
                      </span>
                    )}
                  </span>
                  <span data-scope="space-roles" data-part="summary"
                    className="hub-has-scope hub-scope-space-roles hub-has-part hub-part-summary"
                  >
                    {text.rolePermissionSummary(
                      summary.named.map((permission) => text.permissionLabel(permission)),
                      summary.more,
                    )}
                  </span>
                </span>
                <HubIconButton
                  label={text.editRoleLabel(role.name)}
                  size="sm"
                  icon={<Pencil aria-hidden="true" size={14} />}
                  onClick={() => setDialogTarget({ kind: "edit", role })}
                />
                <HubIconButton
                  label={text.deleteRoleLabel(role.name)}
                  size="sm"
                  tone="danger"
                  icon={<Trash2 aria-hidden="true" size={14} />}
                  onClick={() => deleteRole(role)}
                />
              </li>
            );
          })}
        </ul>
      )}

      <ScopedRoleDialog
        spaceId={spaceId}
        target={dialogTarget}
        held={held}
        roles={roles}
        onClose={() => setDialogTarget(null)}
      />
    </div>
  );
}
