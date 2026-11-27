import { useCallback } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";

import { massDenyScopedMembersAction } from "./scopedModerationActions";
import { summarizeMassDeny, type ScopedMassDenySummary } from "./scopedModerationPackModel";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/**
 * Asks once, then removes or bans `accountIds` in one go (the members panel's selection, or the
 * raid shortcut's recent joins). The confirmation names how many, and stays busy with that count
 * while the batch runs; a toast then says how many went and, with the reasons, how many the Space
 * skipped. `title` is the question; `onDone` runs once it was confirmed and finished.
 */
export function useScopedMassDeny(spaceId: string): (
  request: { action: "kick" | "ban"; accountIds: readonly string[]; title: string },
  onDone?: () => void,
) => void {
  const { messages } = useI18n();
  const confirm = useConfirm();
  const text = messages.scopedSpaces;
  return useCallback(
    ({ action, accountIds, title }, onDone) => {
      const count = accountIds.length;
      void confirm<ScopedMassDenySummary>({
        title,
        description: action === "ban" ? text.banMemberDetail : text.removeMemberDetail,
        confirmLabel: action === "ban" ? text.massBanConfirm(count) : text.massRemoveConfirm(count),
        tone: "danger",
        action: async () => {
          const result = await massDenyScopedMembersAction(scopedSpaceQueryStore, spaceId, action, accountIds);
          if (!result.ok) return { ok: false, message: text.errorMessage(result.errorCode) };
          return { ok: true, value: summarizeMassDeny(result.result) };
        },
      }).then((result) => {
        if (result.status !== "confirmed" || result.value === undefined) return;
        const summary = result.value;
        const done = action === "ban" ? text.massBanned(summary.denied) : text.massRemoved(summary.denied);
        toast.show({
          tone: summary.skipped > 0 ? "warning" : "positive",
          title: done,
          ...(summary.skipped > 0
            ? {
                description: text.massSkippedLine(
                  summary.skipped,
                  summary.byReason.map((entry) => `${text.massSkipReasons[entry.reason]}: ${entry.count}`).join(", "),
                ),
              }
            : {}),
          dedupeKey: `mass-deny:${spaceId}`,
        });
        onDone?.();
      });
    },
    [confirm, spaceId, text],
  );
}
