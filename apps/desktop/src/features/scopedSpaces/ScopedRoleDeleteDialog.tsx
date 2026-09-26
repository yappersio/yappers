import { useCallback } from "react";

import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import type { ConfirmActionResult, ConfirmRequest } from "../../shared/ui/overlay/confirmQueue";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";

import { deleteScopedRoleAction } from "./scopedRoleActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/**
 * The confirmation a role's deletion needs before it runs (design-system
 * 10.5, ADR 0055 plan slice S36b), as a request for the confirmation service
 * (pure): it names the role and says every assignment of it ends for good;
 * `run` deletes it while the dialog stays open and busy, and a typed refusal
 * shows in the dialog's feedback line.
 */
export function scopedRoleDeleteRequest(
  role: ScopedRoleSummary,
  text: MessageCatalog["scopedSpaces"],
  run: () => Promise<ConfirmActionResult<void>>,
): ConfirmRequest {
  return {
    title: text.deleteRoleTitle(role.name),
    description: text.deleteRoleDetail,
    confirmLabel: text.deleteRole,
    tone: "danger",
    action: () => run(),
  };
}

/** Asks to confirm a role's deletion (`scopedRoleDeleteRequest`) and deletes it once given. */
export function useScopedRoleDelete(spaceId: string): (role: ScopedRoleSummary) => void {
  const { messages } = useI18n();
  const confirm = useConfirm();
  const text = messages.scopedSpaces;
  return useCallback(
    (role: ScopedRoleSummary) => {
      void confirm(
        scopedRoleDeleteRequest(role, text, async () => {
          const result = await deleteScopedRoleAction(scopedSpaceQueryStore, spaceId, role.roleId);
          return result.ok ? { ok: true } : { ok: false, message: text.errorMessage(result.errorCode) };
        }),
      );
    },
    [confirm, spaceId, text],
  );
}
