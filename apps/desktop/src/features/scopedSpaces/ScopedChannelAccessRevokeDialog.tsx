import { useCallback } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import type { ConfirmActionResult, ConfirmRequest } from "../../shared/ui/overlay/confirmQueue";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";

import { revokeScopedChannelAccessAction } from "./scopedChannelAccessActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** The grant a revocation would end, with its grantee's display name. */
export interface ScopedChannelAccessRevokeTarget {
  grantId: string;
  name: string;
}

/**
 * The confirmation a grant's revocation needs before it runs (design-system
 * 10.6, ADR 0055 plan slice S36c), as a request for the confirmation service
 * (pure): it names the grantee and says it stops reading the channel unless
 * something else still lets it; `run` revokes the grant while the dialog
 * stays open and busy, and a typed refusal shows in its feedback line.
 */
export function scopedRevokeRequest(
  target: ScopedChannelAccessRevokeTarget,
  text: MessageCatalog["scopedSpaces"],
  run: () => Promise<ConfirmActionResult<void>>,
): ConfirmRequest {
  return {
    title: text.revokeAccessTitle(target.name),
    description: text.revokeAccessDetail,
    confirmLabel: text.revokeAccess,
    tone: "danger",
    action: () => run(),
  };
}

/** Asks to confirm a grant's revocation (`scopedRevokeRequest`) and revokes it once given. */
export function useScopedRevokeAccess(
  spaceId: string,
  channelId: string,
): (target: ScopedChannelAccessRevokeTarget) => void {
  const { messages } = useI18n();
  const confirm = useConfirm();
  const text = messages.scopedSpaces;
  return useCallback(
    (target: ScopedChannelAccessRevokeTarget) => {
      void confirm(
        scopedRevokeRequest(target, text, async () => {
          const result = await revokeScopedChannelAccessAction(scopedSpaceQueryStore, spaceId, channelId, target.grantId);
          return result.ok ? { ok: true } : { ok: false, message: text.errorMessage(result.errorCode) };
        }),
      );
    },
    [channelId, confirm, spaceId, text],
  );
}
