import { useCallback, type ReactNode } from "react";

import type { ScopedPurgeWindow } from "../../bridge/scopedModerationBridge";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import type { ConfirmActionResult, ConfirmRequest } from "../../shared/ui/overlay/confirmQueue";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { heldSpaceCall, spaceCallLine, withCallLines } from "../calls/callImpact";
import { accountIdentityDetails } from "../../shared/ui/identity/AccountIdentity";

import { ScopedPurgeChoice } from "./ScopedPurgeChoice";
import {
  moderationTargetListed,
  runScopedModerationAction,
  type ScopedModerationTarget,
} from "./scopedModerationActions";
import {
  SCOPED_BAN_PURGE_CHOICES,
  SCOPED_PURGE_CHOICES,
  type ScopedBanPurgeChoice,
} from "./scopedPacingModel";
import { scopedModerationKey } from "./scopedSpaceQueryRuntime";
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
  /**
   * What a question about a member shows besides its words: who the account is (`AccountIdentity`)
   * and, for a ban or a purge, which of the member's messages go with it.
   */
  details?: ReactNode;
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
  const details = extras.details === undefined ? {} : { details: extras.details };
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
        ...details,
        confirmLabel: text.removeMember,
        tone: "danger",
        target: stale(text.memberGone(name)),
        action,
      };
    case "ban":
      return {
        title: text.banMemberTitle(name),
        description: text.banMemberDetail,
        ...details,
        confirmLabel: text.banMember,
        tone: "danger",
        typeToConfirm: { expected: name, prompt: admin.banTypePrompt(name) },
        action,
      };
    case "purge":
      return {
        title: text.deleteRecentMessagesTitle(name),
        description: text.deleteRecentMessagesDetail,
        ...details,
        confirmLabel: text.deleteMessagesConfirm,
        tone: "danger",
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
        ...details,
        confirmLabel: text.makeAdmin,
        tone: "neutral",
        target: stale(text.memberGone(name)),
        action,
      };
    case "removeAdmin":
      return {
        title: text.removeAdminTitle(name),
        description: text.removeAdminDetail,
        ...details,
        confirmLabel: text.removeAdmin,
        tone: "danger",
        target: stale(text.memberGone(name)),
        action,
      };
    case "cutUse":
      return {
        title: text.cutUseTitle(name),
        description: text.cutUseDetail,
        ...details,
        confirmLabel: text.cutUseConfirm,
        tone: "danger",
        target: stale(text.memberGone(name)),
        action,
      };
  }
}

/**
 * A moderation refusal as the dialog says it. A member picked from a search can be one the loaded
 * pages do not hold, so a departure meanwhile is the backend's `scoped_not_member` naming that
 * member (R5-C-01): said as "no longer a member", not as the reader's own standing.
 */
export function scopedModerationErrorMessage(
  target: ScopedModerationTarget,
  code: string,
  name: string,
  text: MessageCatalog["scopedSpaces"],
): string {
  const aboutMember =
    target.kind === "kick" ||
    target.kind === "appointAdmin" ||
    target.kind === "removeAdmin" ||
    target.kind === "cutUse";
  return aboutMember && code === "scoped_not_member"
    ? text.transferNotMember(name)
    : text.errorMessage(code);
}

/**
 * Asks for a moderation action's confirmation (`scopedModerationRequest`)
 * and runs it once given. Nothing runs on Cancel or Escape. A leave from a
 * Space whose voice channel the reader is in says the call ends with it (the
 * leave itself ends it first, `leaveScopedSpaceAction`). A ban by a reader who
 * may purge offers to delete the member's messages too, none by default; a
 * purge asks which (P-MODERATION-SCALE), each with how many this device holds.
 */
export function useScopedModeration(
  spaceId: string,
): (target: ScopedModerationTarget, name: string, onSuccess?: () => void) => void {
  const { messages } = useI18n();
  const confirm = useConfirm();
  const text = messages.scopedSpaces;
  const admin = messages.spaceAdmin;
  const calls = messages.calls;
  return useCallback(
    (target: ScopedModerationTarget, name: string, onSuccess?: () => void) => {
      const call = target.kind === "leave" ? heldSpaceCall(spaceId) : null;
      const chosen: { current: ScopedBanPurgeChoice } = {
        current: target.kind === "purge" ? "hour" : "none",
      };
      const purge = purgeDetails(spaceId, target, text, chosen);
      const details =
        "accountId" in target
          ? accountIdentityDetails(target.accountId, { spaceId }, purge)
          : purge;
      const purgeWindow = (): ScopedPurgeWindow | null =>
        chosen.current === "none" ? null : chosen.current;
      void confirm(
        scopedModerationRequest(
          target,
          name,
          text,
          admin,
          async () => {
            const result = await runScopedModerationAction(
              scopedSpaceQueryStore,
              spaceId,
              target,
              purgeWindow(),
            );
            if (result.ok) return { ok: true };
            return {
              ok: false,
              message: scopedModerationErrorMessage(target, result.errorCode, name, text),
            };
          },
          {
            callLines: call === null ? [] : [spaceCallLine(calls, call)],
            isCurrent: () => moderationTargetListed(scopedSpaceQueryStore, spaceId, target),
            ...(details === undefined ? {} : { details }),
          },
        ),
      ).then((result) => {
        if (result.status === "confirmed") onSuccess?.();
      });
    },
    [admin, calls, confirm, spaceId, text],
  );
}

/**
 * The purge choice a ban or a purge asks with: a purge always, a ban only for a
 * reader the Space lets purge (its moderation standing, `canPurge`).
 */
function purgeDetails(
  spaceId: string,
  target: ScopedModerationTarget,
  text: MessageCatalog["scopedSpaces"],
  chosen: { current: ScopedBanPurgeChoice },
): ReactNode | undefined {
  if (target.kind !== "ban" && target.kind !== "purge") return undefined;
  if (target.kind === "ban") {
    const entry = scopedSpaceQueryStore.getState().entries[scopedModerationKey(spaceId)];
    const canPurge = entry?.kind === "moderation" && entry.moderation?.canPurge === true;
    if (!canPurge) return undefined;
  }
  return (
    <ScopedPurgeChoice
      spaceId={spaceId}
      accountId={target.accountId}
      choices={target.kind === "ban" ? SCOPED_BAN_PURGE_CHOICES : SCOPED_PURGE_CHOICES}
      initial={chosen.current}
      label={target.kind === "ban" ? text.banPurgeLabel : text.purgeWindowLabel}
      onChange={(choice) => {
        chosen.current = choice;
      }}
    />
  );
}
