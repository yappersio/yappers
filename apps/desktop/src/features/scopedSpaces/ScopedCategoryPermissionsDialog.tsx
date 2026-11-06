import { useCallback, useEffect, useMemo, useState } from "react";

import {
  scopedCategoryPermissions,
  type ScopedCategoryPermissions,
} from "../../bridge/scopedChannelPermissionsBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { useI18n } from "../../i18n/I18nProvider";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubButton } from "../../shared/ui/primitive/HubButton";

import { ScopedPermissionRules, type ScopedPermissionLayers } from "./ScopedChannelPermissionsSection";
import { setScopedCategoryPermissionOverrideAction } from "./scopedChannelPermissionsActions";
import { fetchScopedSpaceRoles } from "./scopedSpaceQueries";
import { scopedRolesKey } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "./scopedSpaceQueryStore";
import { useSpaceInvalidation } from "./useSpaceInvalidation";

type Read =
  | { phase: "loading"; data: ScopedCategoryPermissions | null }
  | { phase: "ready"; data: ScopedCategoryPermissions }
  | { phase: "error"; data: ScopedCategoryPermissions | null; errorCode: string };

/**
 * A category's permission rules in a dialog (0.0.1 test #39), opened from the category header's
 * menu for an account that holds `manage_roles`: the same rules list and rule editor as a
 * channel's, written to the category, which every channel synced with it inherits. The rules are
 * read through the bridge when the dialog opens and again whenever the Space says it changed.
 */
export function ScopedCategoryPermissionsDialog({
  accountId,
  spaceId,
  categoryId,
  categoryName,
  open,
  onClose,
}: {
  accountId: string;
  spaceId: string;
  categoryId: string;
  categoryName: string;
  open: boolean;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const [read, setRead] = useState<Read>({ phase: "loading", data: null });
  const rolesEntry = useScopedSpaceQuery(accountId, scopedRolesKey(spaceId));
  const roles = rolesEntry?.kind === "roles" ? rolesEntry.roles : [];

  const reload = useCallback(() => {
    scopedCategoryPermissions(spaceId, categoryId).then(
      (data) => setRead({ phase: "ready", data }),
      (error: unknown) =>
        setRead((current) => ({ phase: "error", data: current.data, errorCode: commandErrorCode(error) })),
    );
  }, [categoryId, spaceId]);

  useEffect(() => {
    if (!open) return;
    setRead((current) => ({ phase: "loading", data: current.data }));
    reload();
    void fetchScopedSpaceRoles(scopedSpaceQueryStore, spaceId);
  }, [open, reload, spaceId]);
  useSpaceInvalidation(spaceId, () => {
    if (open) reload();
  });

  const layers = useMemo<ScopedPermissionLayers>(
    () => ({
      entry:
        read.phase === "error"
          ? { status: "error", errorCode: read.errorCode }
          : { status: read.phase === "ready" ? "ready" : "loading", errorCode: null },
      permissions: read.data,
      reload,
      setOverride: async (target, allow, deny) => {
        const result = await setScopedCategoryPermissionOverrideAction(
          spaceId,
          categoryId,
          target,
          allow,
          deny,
        );
        if (result.ok) reload();
        return result;
      },
    }),
    [categoryId, read, reload, spaceId],
  );

  const title = text.categoryPermissionsTitle(categoryName);
  return (
    <HubDialog
      open={open}
      onClose={onClose}
      // The title mixes the UI's words with the category's name: it keeps the UI's language.
      title={title}
      size="md"
      closeLabel={text.close}
      footer={
        <HubButton type="button" variant="secondary" onClick={onClose}>
          {text.close}
        </HubButton>
      }
    >
      <ScopedPermissionRules kind="category" label={title} heading={null} layers={layers} roles={roles} />
    </HubDialog>
  );
}
