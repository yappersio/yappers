import { useEffect } from "react";
import { useStore } from "zustand";
import { inboxStore, setBuddyNudge } from "../../app/notifications/inboxStore";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { toast } from "../../shared/ui/overlay/toast";
import { useBackupBuddyCopy } from "./backupBuddyCopy";
import { openBackupBuddy } from "./backupBuddyStore";
import { useAppLockStore } from "../lock/appLockStore";
import { windowAttention } from "../../app/notifications/windowAttention";
import { notificationPreferencesStore } from "../../app/notifications/notificationPreferences";
import { inboxPreferencesStore } from "../../app/notifications/inboxPreferences";
export function BackupBuddyNudge({ accountId }: { accountId: string }) {
  const nudge = useStore(inboxStore, (s) => s.nudge);
  const text = useBackupBuddyCopy();
  const unlocked = useAppLockStore((s) => s.status?.locked === false);
  const quiet = useStore(notificationPreferencesStore, (s) => s.preferences.doNotDisturb);
  const enabled = useStore(inboxPreferencesStore, (s) => s.preferences.categories.backup);
  useEffect(() => {
    if (!nudge || !unlocked || quiet || !enabled) return;
    const show = () => {
      if (
        !windowAttention.attended() ||
        inboxStore.getState().accountId !== accountId ||
        !inboxStore.getState().nudge
      )
        return;
      const load = canonicalStore.getState().loadState;
      if (
        load.kind !== "ready" ||
        load.snapshot.account.state !== "ready" ||
        load.snapshot.account.accountId !== accountId
      )
        return;
      const friend = load.snapshot.account.contacts.find((contact) => contact.state === "accepted");
      if (!friend) return;
      setBuddyNudge(true);
      toast.show({
        tone: "info",
        title: text.nudge,
        dedupeKey: `backup-first-friend:${accountId}`,
        action: {
          label: text.nudgeAction,
          onAction: () =>
            openBackupBuddy(
              friend.accountId,
              friend.profile?.displayName ?? friend.accountId.slice(0, 12),
            ),
        },
      });
    };
    show();
    return windowAttention.onAttended(show);
  }, [accountId, nudge, unlocked, quiet, enabled, text.nudge, text.nudgeAction]);
  return null;
}
