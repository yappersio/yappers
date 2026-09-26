import { useCallback } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import type { ConfirmActionResult, ConfirmRequest } from "../../shared/ui/overlay/confirmQueue";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";

import { runScopedModerationAction, type ScopedModerationTarget } from "./scopedModerationActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/**
 * The confirmation a kick, ban, leave or Admin change needs before it runs
 * (design-system 10.7, ADR 0055 plan slices S36a and S36b), as a request for
 * the app's confirmation service (pure): it names the member as the panel
 * names them and says what follows; a ban waits for that name typed exactly,
 * since it keeps them out until someone unbans them; making someone an Admin
 * is neutral, everything that takes something away is danger. `run` performs
 * the action while the dialog stays open and busy, and a typed refusal shows
 * in the dialog's feedback line.
 */
export function scopedModerationRequest(
  target: ScopedModerationTarget,
  name: string,
  text: MessageCatalog["scopedSpaces"],
  admin: MessageCatalog["spaceAdmin"],
  run: () => Promise<ConfirmActionResult<void>>,
): ConfirmRequest {
  const action = () => run();
  switch (target.kind) {
    case "kick":
      return {
        title: text.removeMemberTitle(name),
        description: text.removeMemberDetail,
        confirmLabel: text.removeMember,
        tone: "danger",
        action,
      };
    case "ban":
      return {
        title: text.banMemberTitle(name),
        description: text.banMemberDetail,
        confirmLabel: text.banMember,
        tone: "danger",
        typeToConfirm: { expected: name, prompt: admin.banTypePrompt(name) },
        action,
      };
    case "leave":
      return {
        title: text.leaveSpaceTitle,
        description: text.leaveSpaceDetail,
        confirmLabel: text.leaveSpace,
        tone: "danger",
        action,
      };
    case "appointAdmin":
      return {
        title: text.makeAdminTitle(name),
        description: text.makeAdminDetail,
        confirmLabel: text.makeAdmin,
        tone: "neutral",
        action,
      };
    case "removeAdmin":
      return {
        title: text.removeAdminTitle(name),
        description: text.removeAdminDetail,
        confirmLabel: text.removeAdmin,
        tone: "danger",
        action,
      };
  }
}

/**
 * Asks for a moderation action's confirmation (`scopedModerationRequest`)
 * and runs it once given. Nothing runs on Cancel or Escape.
 */
export function useScopedModeration(spaceId: string): (target: ScopedModerationTarget, name: string) => void {
  const { messages } = useI18n();
  const confirm = useConfirm();
  const text = messages.scopedSpaces;
  const admin = messages.spaceAdmin;
  return useCallback(
    (target: ScopedModerationTarget, name: string) => {
      void confirm(
        scopedModerationRequest(target, name, text, admin, async () => {
          const result = await runScopedModerationAction(scopedSpaceQueryStore, spaceId, target);
          return result.ok ? { ok: true } : { ok: false, message: text.errorMessage(result.errorCode) };
        }),
      );
    },
    [admin, confirm, spaceId, text],
  );
}
