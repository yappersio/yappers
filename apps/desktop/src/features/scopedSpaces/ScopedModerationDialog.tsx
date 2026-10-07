import { useCallback } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import type { ConfirmActionResult, ConfirmRequest } from "../../shared/ui/overlay/confirmQueue";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { heldSpaceCall, spaceCallLine, withCallLines } from "../calls/callImpact";

import {
  moderationTargetListed,
  runScopedModerationAction,
  type ScopedModerationTarget,
} from "./scopedModerationActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** What a moderation question adds to its plain words. */
export interface ScopedModerationExtras {
  /** What else a leave ends -- the call the reader is in there (`callImpact.ts`) -- with it. */
  callLines?: readonly string[];
  /**
   * Whether the member (or, for a leave, the Space) the question is about is still listed; a
   * question about one that is not closes itself with a word for why. Absent: it always holds.
   */
  isCurrent?(): boolean;
}

/**
 * The confirmation a kick, ban, leave or Admin change needs before it runs
 * (design-system 10.7, ADR 0055 plan slices S36a and S36b), as a request for
 * the app's confirmation service (pure): it names the member as the panel
 * names them and says what follows; a ban waits for that name typed exactly,
 * since it keeps them out until someone unbans them; making someone an Admin
 * is neutral, everything that takes something away is danger. `run` performs
 * the action while the dialog stays open and busy, and a typed refusal shows
 * in the dialog's feedback line. A member who leaves meanwhile, or a Space the
 * reader already left, closes the question (`extras.isCurrent`); a ban does not
 * wait on it, since a ban needs no member.
 */
export function scopedModerationRequest(
  target: ScopedModerationTarget,
  name: string,
  text: MessageCatalog["scopedSpaces"],
  admin: MessageCatalog["spaceAdmin"],
  run: () => Promise<ConfirmActionResult<void>>,
  extras: ScopedModerationExtras = {},
): ConfirmRequest {
  const action = () => run();
  const stale = (invalidatedMessage: string): ConfirmRequest["target"] =>
    extras.isCurrent === undefined
      ? undefined
      : {
          key: `moderation:${target.kind}:${"accountId" in target ? target.accountId : "self"}`,
          isCurrent: extras.isCurrent,
          invalidatedMessage,
        };
  switch (target.kind) {
    case "kick":
      return {
        title: text.removeMemberTitle(name),
        description: text.removeMemberDetail,
        confirmLabel: text.removeMember,
        tone: "danger",
        target: stale(text.memberGone(name)),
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
        description: withCallLines(text.leaveSpaceDetail, extras.callLines ?? []),
        confirmLabel: text.leaveSpace,
        tone: "danger",
        target: stale(text.leaveSpaceGone),
        action,
      };
    case "appointAdmin":
      return {
        title: text.makeAdminTitle(name),
        description: text.makeAdminDetail,
        confirmLabel: text.makeAdmin,
        tone: "neutral",
        target: stale(text.memberGone(name)),
        action,
      };
    case "removeAdmin":
      return {
        title: text.removeAdminTitle(name),
        description: text.removeAdminDetail,
        confirmLabel: text.removeAdmin,
        tone: "danger",
        target: stale(text.memberGone(name)),
        action,
      };
    case "cutUse":
      return {
        title: text.cutUseTitle(name),
        description: text.cutUseDetail,
        confirmLabel: text.cutUseConfirm,
        tone: "danger",
        target: stale(text.memberGone(name)),
        action,
      };
  }
}

/**
 * Asks for a moderation action's confirmation (`scopedModerationRequest`)
 * and runs it once given. Nothing runs on Cancel or Escape. A leave from a
 * Space whose voice channel the reader is in says the call ends with it (the
 * leave itself ends it first, `leaveScopedSpaceAction`).
 */
export function useScopedModeration(spaceId: string): (target: ScopedModerationTarget, name: string) => void {
  const { messages } = useI18n();
  const confirm = useConfirm();
  const text = messages.scopedSpaces;
  const admin = messages.spaceAdmin;
  const calls = messages.calls;
  return useCallback(
    (target: ScopedModerationTarget, name: string) => {
      const call = target.kind === "leave" ? heldSpaceCall(spaceId) : null;
      void confirm(
        scopedModerationRequest(
          target,
          name,
          text,
          admin,
          async () => {
            const result = await runScopedModerationAction(scopedSpaceQueryStore, spaceId, target);
            if (result.ok) return { ok: true };
            return { ok: false, message: text.errorMessage(result.errorCode) };
          },
          {
            callLines: call === null ? [] : [spaceCallLine(calls, call)],
            isCurrent: () => moderationTargetListed(scopedSpaceQueryStore, spaceId, target),
          },
        ),
      );
    },
    [admin, calls, confirm, spaceId, text],
  );
}
