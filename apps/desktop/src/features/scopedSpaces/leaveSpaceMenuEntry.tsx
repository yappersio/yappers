import { LogOut } from "lucide-react";
import type { MessageCatalog } from "../../i18n/types";
import type { Confirm } from "../../shared/ui/overlay/useConfirm";
import type { HubMenuEntry } from "../../shared/ui/primitive/HubMenu";
import { CALL_NOT_ENDED, heldSpaceCall, spaceCallLine, withCallLines } from "../calls/callImpact";
import { leaveScopedSpaceAction } from "./scopedModerationActions";
import { SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** The Space header offers the same confirmed departure as the switcher's context menu. */
export function leaveSpaceMenuEntry(spaceId: string, messages: MessageCatalog, confirm: Confirm): HubMenuEntry {
  const text = messages.scopedSpaces;
  return {
    id: "leave", label: text.leaveSpace, tone: "danger", icon: <LogOut aria-hidden="true" />,
    onSelect: () => {
      const accountId = scopedSpaceQueryStore.getState().accountId;
      const call = heldSpaceCall(spaceId);
      void confirm({
        title: text.leaveSpaceTitle,
        description: withCallLines(text.leaveSpaceDetail, call === null ? [] : [spaceCallLine(messages.calls, call)]),
        confirmLabel: text.leaveSpace, tone: "danger",
        target: {
          key: `leave:${accountId}:${spaceId}`,
          isCurrent: () => {
            const current = scopedSpaceQueryStore.getState();
            const entry = current.entries[SCOPED_SPACE_LIST_KEY];
            return accountId !== null && current.accountId === accountId && entry?.kind === "spaceList" && entry.spaces.some(space => space.spaceId === spaceId && space.isMember && !space.isOwner && !space.archived);
          },
        },
        action: async () => {
          const result = await leaveScopedSpaceAction(scopedSpaceQueryStore, spaceId);
          return result.ok ? { ok: true } : { ok: false, message: result.errorCode === CALL_NOT_ENDED ? messages.calls.endFailed : text.errorMessage(result.errorCode) };
        },
      });
    },
  };
}
