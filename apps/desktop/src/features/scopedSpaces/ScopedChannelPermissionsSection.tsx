import { Globe, Pencil, Plus, Tags, Trash2 } from "lucide-react";
import { useCallback, useMemo, useState } from "react";

import type {
  ScopedChannelPermissionOverride,
  ScopedPermission,
  ScopedPermissionTarget,
} from "../../bridge/scopedChannelPermissionsBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import type { ConfirmActionResult, ConfirmRequest } from "../../shared/ui/overlay/confirmQueue";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";

import {
  ScopedChannelPermissionDialog,
  type ScopedChannelPermissionEditTarget,
} from "./ScopedChannelPermissionDialog";
import { ScopedChannelSyncRow } from "./ScopedChannelSyncRow";
import { fetchScopedChannelPermissions } from "./scopedChannelPermissionsQuery";
import { setScopedChannelPermissionOverrideAction } from "./scopedChannelPermissionsActions";
import {
  addableScopedTargets,
  listedScopedOverrides,
  scopedChannelMaySyncToCategory,
  scopedChannelStanding,
  scopedPermissionTargetName,
  type ScopedChannelStanding,
} from "./scopedChannelPermissionsModel";
import type { ScopedActionResult } from "./scopedSpaceActions";
import {
  scopedSpaceQueryStore,
  type ScopedQueryEntry,
  type ScopedQueryStatus,
} from "./scopedSpaceQueryStore";
import { scopedListPhase } from "./scopedSpaceViewModel";
import { useScopedChannelPermissionChanges } from "./useScopedSyncChannelPermissions";

/**
 * The confirmation a rule's removal needs before it runs, as a request for the
 * confirmation service (pure): it names the target and says (`detail`) its
 * permissions here go back to the Space's; `run` clears the rule while the
 * dialog stays open and busy, and a typed refusal shows in its feedback line.
 */
export function scopedRemovePermissionRuleRequest(
  name: string,
  detail: string,
  text: MessageCatalog["scopedSpaces"],
  run: () => Promise<ConfirmActionResult<void>>,
): ConfirmRequest {
  return {
    title: text.removePermissionRuleTitle(name),
    description: detail,
    confirmLabel: text.removePermissionRule,
    tone: "danger",
    action: () => run(),
  };
}

/** Asks to confirm a rule's removal and clears the target's override once given. */
function useScopedRemovePermissionRule(
  detail: string,
  setOverride: ScopedPermissionLayers["setOverride"],
): (target: ScopedPermissionTarget, name: string) => void {
  const { messages } = useI18n();
  const confirm = useConfirm();
  const text = messages.scopedSpaces;
  return useCallback(
    (target: ScopedPermissionTarget, name: string) => {
      void confirm(
        scopedRemovePermissionRuleRequest(name, detail, text, async () => {
          const result = await setOverride(target, [], []);
          return result.ok
            ? { ok: true }
            : { ok: false, message: text.errorMessage(result.errorCode) };
        }),
      );
    },
    [confirm, detail, setOverride, text],
  );
}

/**
 * What a permission-rules list reads and edits, whether a channel's or a category's: the entry's
 * status, the rules and what the reader holds, a reload for a failed read, and the write of one
 * target's whole layer (both lists empty clears it).
 */
export interface ScopedPermissionLayers {
  entry: { status: ScopedQueryStatus; errorCode: string | null } | null;
  /** `null` until a read first succeeds. */
  permissions: {
    permissions: readonly ScopedPermission[];
    overrides: readonly ScopedChannelPermissionOverride[];
  } | null;
  reload(): void;
  setOverride(
    target: ScopedPermissionTarget,
    allow: readonly ScopedPermission[],
    deny: readonly ScopedPermission[],
  ): Promise<ScopedActionResult>;
}

/** Where a channel stands against its category's rules (0.0.1 test #39). */
export interface ScopedChannelSyncInfo {
  standing: ScopedChannelStanding;
  /** The live category the channel sits in, to sync with; `null` while it sits in none or follows it already. */
  syncWith: string | null;
  /** Makes the channel follow `syncWith`, after its own confirmation. */
  onSync(): void;
  /** Makes what applies the channel's own, after its own confirmation; offered while it follows a category. */
  onKeepOwn(): void;
}

/**
 * The permission rules of one channel or category (7f; categories 0.0.1 test #39), for an account
 * holding `manage_roles` (the backend asks it of whoever writes an override): the rules that
 * change what a role or everyone may add reactions to, attach, pin or stream -- everyone, then
 * roles -- each with its allowed and denied permissions, Edit, and a danger Remove behind a
 * confirmation naming the target, then "Add rule". A channel in a category also states whether it
 * follows the category's rules or keeps its own, with Sync as the way back (`sync`). Adding and
 * editing happen in `ScopedChannelPermissionDialog`, so the section grows only by its rules, as
 * the Access section does. A failed refresh keeps the list with its error line.
 */
export function ScopedPermissionRules({
  kind,
  label,
  heading,
  layers,
  roles,
  sync = null,
}: {
  kind: "channel" | "category";
  /** The section's accessible name. */
  label: string;
  /** The visible title; `null` where a dialog title already says it. */
  heading: string | null;
  layers: ScopedPermissionLayers;
  roles: readonly ScopedRoleSummary[];
  sync?: ScopedChannelSyncInfo | null;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const { entry, reload, setOverride } = layers;
  const remove = useScopedRemovePermissionRule(
    kind === "channel" ? text.removePermissionRuleDetail : text.removeCategoryPermissionRuleDetail,
    setOverride,
  );
  const stated = layers.permissions;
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
      .join(" · ");

  return (
    <section data-scope="space-channel-permissions" data-part="root" aria-label={label}
      className="hub-empty-body hub-has-scope hub-scope-space-channel-permissions hub-has-part hub-part-root"
    >
      {heading !== null && (
        <h3 data-scope="space-channel-permissions" data-part="title"
          className="hub-has-scope hub-scope-space-channel-permissions hub-has-part hub-part-title"
        >
          {heading}
        </h3>
      )}

      {phase === "ready" && sync !== null && <ScopedChannelSyncRow sync={sync} />}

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
            <HubButton type="button" variant="secondary" size="sm" onClick={reload}>
              {text.retry}
            </HubButton>
          }
        />
      )}

      {phase === "ready" && entry?.status === "error" && (
        <p data-scope="space-channel-permissions" data-part="message" role="alert"
          className="hub-has-scope hub-scope-space-channel-permissions hub-has-part hub-part-message"
        >
          {text.errorMessage(entry.errorCode)}
        </p>
      )}

      {phase === "ready" && (
        <>
          {listed.length === 0 ? (
            <p data-scope="space-channel-permissions" data-part="hint"
              className="hub-has-scope hub-scope-space-channel-permissions hub-has-part hub-part-hint"
            >
              {kind === "channel" ? text.channelPermissionsEmpty : text.categoryPermissionsEmpty}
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
                        <span data-user-text="">{name}</span>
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
              setOverride={setOverride}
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

/**
 * A channel's Permissions section (7f): its rules (the entry's effective ones; a synced channel
 * states its category's) and where it stands against its category's. `entry` is the channel's
 * permissions entry, which every `space` invalidation refetches.
 */
export function ScopedChannelPermissionsSection({
  spaceId,
  channelId,
  channelName,
  categoryName,
  entry,
  roles,
}: {
  spaceId: string;
  channelId: string;
  channelName: string;
  /** The name of the category the channel sits in, if any. */
  categoryName: string | null;
  entry: ScopedQueryEntry | null;
  roles: readonly ScopedRoleSummary[];
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const data = entry?.kind === "channelPermissions" ? entry : null;
  const stated = data?.permissions ?? null;
  const changes = useScopedChannelPermissionChanges(spaceId);
  const layers = useMemo<ScopedPermissionLayers>(
    () => ({
      entry: data,
      permissions: stated,
      reload: () => void fetchScopedChannelPermissions(scopedSpaceQueryStore, spaceId, channelId),
      setOverride: (target, allow, deny) =>
        setScopedChannelPermissionOverrideAction(
          scopedSpaceQueryStore,
          spaceId,
          channelId,
          target,
          allow,
          deny,
        ),
    }),
    [channelId, data, spaceId, stated],
  );
  // Shown for a channel in a category, and for one that follows a category wherever it sits.
  const standing = stated === null ? null : scopedChannelStanding(stated);
  const sync =
    stated === null || standing === null || (stated.categoryId === null && standing.kind === "own")
      ? null
      : {
          standing,
          syncWith: scopedChannelMaySyncToCategory(stated) ? categoryName : null,
          onSync: () => {
            if (categoryName !== null) changes.sync(channelId, channelName, categoryName);
          },
          onKeepOwn: () => changes.keepOwn(channelId, channelName),
        };
  return (
    <ScopedPermissionRules
      kind="channel"
      label={text.channelPermissionsHeading}
      heading={text.channelPermissionsHeading}
      layers={layers}
      roles={roles}
      sync={sync}
    />
  );
}
