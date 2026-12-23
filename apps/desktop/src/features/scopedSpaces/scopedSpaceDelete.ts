// Deleting a Space, as its owner (test round 1, T29a; decision, 2026-09-29: "as
// Discord does"): a confirmation that says it cannot be undone and waits for
// the Space's exact name typed, then deletes it for everyone. Like the
// moderation confirmations, the request is pure and the hook runs it through
// the app's confirmation service, so nothing runs on Cancel or Escape.
//
// The app password (T30) is the second thing Discord-style deletion asks for
// once one is set, as Discord asks for a 2FA code. Its field and its check
// arrive as a `ScopedSpaceDeleteGuard`, which this request shows under the
// typed name and runs before anything is deleted; nothing else here changes
// when it lands.
//
// A Space whose voice channel the owner is in (and may be sharing a screen in)
// says the call ends with it (`callLines`); the deletion itself ends the call
// first, after the guard passed (`deleteScopedSpaceAction`).

import { useCallback, type ReactNode } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import type { ConfirmActionResult, ConfirmRequest } from "../../shared/ui/overlay/confirmQueue";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { heldSpaceCall, spaceCallLine, withCallLines } from "../calls/callImpact";

import { deleteScopedSpaceAction } from "./scopedSpaceManageActions";
import { SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** An extra check a Space's deletion waits for besides the typed name (T30: the app password). */
export interface ScopedSpaceDeleteGuard {
  /** What the dialog shows under the typed name, such as the password field. */
  details: ReactNode;
  /** Runs when the button is pressed, before the Space is deleted; a refusal shows in the dialog and deletes nothing. */
  verify(): Promise<ConfirmActionResult<void>>;
}

export interface ScopedSpaceDeleteRequestInput {
  spaceId: string;
  name: string;
  copy: MessageCatalog["spaceManage"];
  /** Whether the Space is still the reader's to delete; a dialog for one that is not closes itself. */
  isCurrent(): boolean;
  /** Deletes the Space; its refusal words are already the dialog's. */
  run(): Promise<ConfirmActionResult<void>>;
  guard?: ScopedSpaceDeleteGuard;
  /** What else the deletion ends: the call the owner is in there, said in the question. */
  callLines?: readonly string[];
}

export function scopedSpaceDeleteRequest(input: ScopedSpaceDeleteRequestInput): ConfirmRequest {
  const { spaceId, name, copy, guard } = input;
  return {
    title: copy.deleteSpaceTitle(name),
    description: withCallLines(copy.deleteSpaceDetail, input.callLines ?? []),
    details: guard?.details,
    confirmLabel: copy.deleteSpaceConfirm,
    tone: "danger",
    typeToConfirm: { expected: name, prompt: copy.deleteSpaceTypePrompt(name) },
    target: {
      key: `delete-space:${spaceId}`,
      isCurrent: input.isCurrent,
      invalidatedMessage: copy.deleteSpaceStale,
    },
    action: async () => {
      if (guard !== undefined) {
        const checked = await guard.verify();
        if (!checked.ok) return checked;
      }
      return input.run();
    },
  };
}

/**
 * Whether the listed Space is still the reader's to delete: it is in the last
 * settled Space list, owned by the reader. Anything unsettled says nothing yet.
 */
export function ownsListedScopedSpace(spaceId: string): boolean {
  const list = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
  if (list?.kind !== "spaceList" || list.status !== "ready") return true;
  return list.spaces.some((space) => space.spaceId === spaceId && space.isOwner);
}

/** Asks for the deletion's confirmation (`scopedSpaceDeleteRequest`) and deletes the Space once it is given. */
export function useScopedSpaceDelete(
  space: { spaceId: string; name: string },
  guard?: ScopedSpaceDeleteGuard,
): () => void {
  const { messages } = useI18n();
  const confirm = useConfirm();
  const copy = messages.spaceManage;
  const calls = messages.calls;
  const { spaceId, name } = space;
  return useCallback(() => {
    const call = heldSpaceCall(spaceId);
    void confirm(
      scopedSpaceDeleteRequest({
        spaceId,
        name,
        copy,
        guard,
        callLines: call === null ? [] : [spaceCallLine(calls, call)],
        isCurrent: () => ownsListedScopedSpace(spaceId),
        run: async () => {
          const result = await deleteScopedSpaceAction(scopedSpaceQueryStore, spaceId);
          return result.ok ? { ok: true } : { ok: false, message: copy.errorMessage(result.errorCode) };
        },
      }),
    );
  }, [calls, confirm, copy, guard, name, spaceId]);
}
