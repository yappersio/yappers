import { Globe, Pencil, Plus, Tags, Trash2 } from "lucide-react";
import { useCallback, useMemo, useState } from "react";

import type {
  ScopedChannelPermissionOverride,
  ScopedPermissionTarget,
} from "../../bridge/scopedChannelPermissionsBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { userTextLang } from "../../shared/theme/userTextLang";
import type { ConfirmActionResult, ConfirmRequest } from "../../shared/ui/overlay/confirmQueue";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";

import {
  ScopedChannelPermissionDialog,
  type ScopedChannelPermissionEditTarget,
} from "./ScopedChannelPermissionDialog";
import { fetchScopedChannelPermissions } from "./scopedChannelPermissionsQuery";
import { setScopedChannelPermissionOverrideAction } from "./scopedChannelPermissionsActions";
import {
  addableScopedTargets,
  listedScopedOverrides,
  scopedPermissionTargetName,
} from "./scopedChannelPermissionsModel";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "./scopedSpaceQueryStore";
import { scopedListPhase } from "./scopedSpaceViewModel";

/**
 * The confirmation a rule's removal needs before it runs, as a request for the
 * confirmation service (pure): it names the target and says its permissions
 * here go back to the Space's; `run` clears the rule while the dialog stays
 * open and busy, and a typed refusal shows in its feedback line.
 */
export function scopedRemovePermissionRuleRequest(
  name: string,
  text: MessageCatalog["scopedSpaces"],
  run: () => Promise<ConfirmActionResult<void>>,
): ConfirmRequest {
  return {
    title: text.removePermissionRuleTitle(name),
    description: text.removePermissionRuleDetail,
    confirmLabel: text.removePermissionRule,
    tone: "danger",
    action: () => run(),
  };
}

/** Asks to confirm a rule's removal and clears the target's override once given. */
function useScopedRemovePermissionRule(
  spaceId: string,
  channelId: string,
): (target: ScopedPermissionTarget, name: string) => void {
  const { messages } = useI18n();
  const confirm = useConfirm();
  const text = messages.scopedSpaces;
  return useCallback(
    (target: ScopedPermissionTarget, name: string) => {
      void confirm(
        scopedRemovePermissionRuleRequest(name, text, async () => {
          const result = await setScopedChannelPermissionOverrideAction(
            scopedSpaceQueryStore,
            spaceId,
            channelId,
            target,
            [],
            [],
          );
          return result.ok
            ? { ok: true }
            : { ok: false, message: text.errorMessage(result.errorCode) };
        }),
      );
    },
    [channelId, confirm, spaceId, text],
  );
}

/**
 * A channel's Permissions section (7f), for an account holding `manage_roles`
 * (the backend asks it of whoever writes an override): the rules that change
 * what a role or everyone may add reactions to, attach, pin or stream here --
 * everyone, then roles -- each with its allowed and denied permissions, Edit,
 * and a danger Remove behind a confirmation naming the target, then "Add rule".
 * Adding and editing happen in `ScopedChannelPermissionDialog`, so the section
 * grows only by its rules, as the Access section does. `entry` is the
 * channel's permissions entry, which every `space` invalidation refetches; a
 * failed refresh keeps the list with its error line.
 */
export function ScopedChannelPermissionsSection({
  spaceId,
  channelId,
  entry,
  roles,
}: {
  spaceId: string;
  channelId: string;
  entry: ScopedQueryEntry | null;
  roles: readonly ScopedRoleSummary[];
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const remove = useScopedRemovePermissionRule(spaceId, channelId);
  const data = entry?.kind === "channelPermissions" ? entry : null;
  const stated = data?.permissions ?? null;
  const overrides = useMemo(() => stated?.overrides ?? [], [stated]);
  const held = stated?.permissions ?? [];
  const phase = scopedListPhase(entry, stated === null ? 0 : 1);
  const listed = useMemo(() => listedScopedOverrides(overrides, roles), [overrides, roles]);
  const canAdd = addableScopedTargets(overrides, roles).length > 0;
  // The dialog's rule (null: a new one), and a fresh dialog for every opening.
  const [dialog, setDialog] = useState<{
    editing: ScopedChannelPermissionEditTarget | null;
    serial: number;
  } | null>(null);
  const [dialogOpen, setDialogOpen] = useState(false);
  const openDialog = (editing: ScopedChannelPermissionEditTarget | null) => {
    setDialog((current) => ({ editing, serial: (current?.serial ?? 0) + 1 }));
    setDialogOpen(true);
  };
  const summary = (override: ScopedChannelPermissionOverride) =>
    [
      override.allow.length > 0
        ? text.permissionRuleAllowed(override.allow.map(text.permissionLabel).join(", "))
        : null,
      override.deny.length > 0
        ? text.permissionRuleDenied(override.deny.map(text.permissionLabel).join(", "))
        : null,
    ]
      .filter((part) => part !== null)
      .join(" \u00b7 ");

  return (
    <section data-scope="space-channel-permissions" data-part="root" aria-label={text.channelPermissionsHeading}
      className="hub-empty-body hub-has-scope hub-scope-space-channel-permissions hub-has-part hub-part-root"
    >
      <h3 data-scope="space-channel-permissions" data-part="title"
        className="hub-has-scope hub-scope-space-channel-permissions hub-has-part hub-part-title"
      >
        {text.channelPermissionsHeading}
      </h3>

      {phase === "loading" && (
        <div data-scope="space-channel-permissions" data-part="loading" role="status" aria-label={text.channelPermissionsLoading}
          className="hub-has-scope hub-scope-space-channel-permissions hub-has-part hub-part-loading"
        >
          <HubSkeleton shape="line" width="long" />
          <HubSkeleton shape="line" width="medium" />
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
              onClick={() => void fetchScopedChannelPermissions(scopedSpaceQueryStore, spaceId, channelId)}
            >
              {text.retry}
            </HubButton>
          }
        />
      )}

      {phase === "ready" && data?.status === "error" && (
        <p data-scope="space-channel-permissions" data-part="message" role="alert"
          className="hub-has-scope hub-scope-space-channel-permissions hub-has-part hub-part-message"
        >
          {text.errorMessage(data.errorCode)}
        </p>
      )}

      {phase === "ready" && (
        <>
          {listed.length === 0 ? (
            <p data-scope="space-channel-permissions" data-part="hint"
              className="hub-has-scope hub-scope-space-channel-permissions hub-has-part hub-part-hint"
            >
              {text.channelPermissionsEmpty}
            </p>
          ) : (
            <ul data-scope="space-channel-permissions" data-part="list"
              className="hub-has-scope hub-scope-space-channel-permissions hub-has-part hub-part-list"
            >
              {listed.map((override) => {
                const name = scopedPermissionTargetName(override.target, roles, text);
                return (
                  <li
                    key={override.target.kind === "role" ? override.target.roleId : "everyone"}
                    data-scope="space-channel-permissions"
                    data-part="row"
                    data-kind={override.target.kind}
                    className="hub-has-scope hub-scope-space-channel-permissions hub-has-part hub-part-row"
                  >
                    <span data-scope="space-channel-permissions" data-part="target"
                      className="hub-has-scope hub-scope-space-channel-permissions hub-has-part hub-part-target"
                    >
                      {override.target.kind === "everyone" ? (
                        <Globe aria-hidden="true" size={14} />
                      ) : (
                        <Tags aria-hidden="true" size={14} />
                      )}
                      <span data-scope="space-channel-permissions" data-part="target-text"
                        className="hub-has-scope hub-scope-space-channel-permissions hub-has-part hub-part-target-text"
                      >
                        <span lang={userTextLang(name)}>{name}</span>
                        <span data-scope="space-channel-permissions" data-part="summary"
                          className="hub-has-scope hub-scope-space-channel-permissions hub-has-part hub-part-summary"
                        >
                          {summary(override)}
                        </span>
                      </span>
                    </span>
                    <HubIconButton
                      size="sm"
                      label={text.editPermissionRuleLabel(name)}
                      aria-haspopup="dialog"
                      icon={<Pencil aria-hidden="true" size={14} />}
                      onClick={() => openDialog({ override, name })}
                    />
                    <HubIconButton
                      size="sm"
                      tone="danger"
                      label={text.removePermissionRuleLabel(name)}
                      icon={<Trash2 aria-hidden="true" size={14} />}
                      onClick={() => remove(override.target, name)}
                    />
                  </li>
                );
              })}
            </ul>
          )}
          {canAdd && (
            <HubButton
              type="button"
              variant="secondary"
              size="sm"
              icon={<Plus aria-hidden="true" size={14} />}
              aria-haspopup="dialog"
              onClick={() => openDialog(null)}
            >
              {text.addAccessRule}
            </HubButton>
          )}
          {dialog !== null && (
            <ScopedChannelPermissionDialog
              key={dialog.serial}
              open={dialogOpen}
              onClose={() => setDialogOpen(false)}
              spaceId={spaceId}
              channelId={channelId}
              overrides={overrides}
              roles={roles}
              held={held}
              editing={dialog.editing}
            />
          )}
        </>
      )}
    </section>
  );
}
