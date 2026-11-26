import { applyBackupBuddyStatus } from "./backupBuddyStore";
import { useEffect, useRef, useState } from "react";
import { useStore } from "zustand";
import { ShieldCheck } from "lucide-react";
import { commandErrorCode } from "../../bridge/commandErrors";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { useI18n } from "../../i18n/I18nProvider";
import { canonicalStore, useCanonicalStore } from "../../state/canonical/canonicalStore";
import { useRootPassword } from "../lock/useRootPassword";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { useBackupBuddyCopy } from "./backupBuddyCopy";
import { backupTrustNotice, buddyProtection } from "./backupBuddyModel";
import { setBuddyTrust } from "./backupBuddyActions";
import { backupBuddyStore, refreshBackupBuddies } from "./backupBuddyStore";
import "./backupBuddies.css";

/** The only trust flow; every entry point opens this account-bound host. */
export function BackupBuddyFlow({ accountId }: { accountId: string }) {
  const flow = useStore(backupBuddyStore, (state) => state.flow);
  const status = useStore(backupBuddyStore, (state) => state.status);
  const friends = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.contacts
      : null,
  );
  const text = useBackupBuddyCopy();
  const { messages, locale } = useI18n();
  const confirm = useConfirm();
  const password = useRootPassword(accountId);
  const [busy, setBusy] = useState(false);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, [accountId]);
  const close = () => {
    if (!busy) backupBuddyStore.setState({ flow: null });
  };
  if (!flow) return password.prompt;
  const buddy = status?.buddies.find((entry) => entry.accountId === flow.peer);
  const friend = friends?.some(
    (entry) => entry.accountId === flow.peer && entry.state === "accepted",
  );
  async function change() {
    if (!flow || !status || !friend || busy) return;
    const revoke = buddy?.trusted === true;
    // One decision on this sheet: Add goes straight to the password (when one is set) and the
    // command. Removing is destructive, so only that direction asks once more.
    if (revoke) {
      const answer = await confirm({
        title: text.stopTitle,
        description: `${flow.name} — ${text.stopDescription}`,
        confirmLabel: text.stop,
        tone: "danger",
        target: {
          key: `buddy:${accountId}:${flow.peer}:${revoke}`,
          invalidatedMessage: text.failed,
          isCurrent: () => {
            const state = backupBuddyStore.getState(),
              load = canonicalStore.getState().loadState;
            return (
              state.accountId === accountId &&
              state.flow?.peer === flow.peer &&
              state.status?.buddies.find((entry) => entry.accountId === flow.peer)?.trusted ===
                true &&
              load.kind === "ready" &&
              load.snapshot.account.state === "ready" &&
              load.snapshot.account.accountId === accountId &&
              load.snapshot.account.contacts.some(
                (contact) => contact.accountId === flow.peer && contact.state === "accepted",
              )
            );
          },
        },
      });
      if (answer.status !== "confirmed" || !alive.current ||
        backupBuddyStore.getState().accountId !== accountId) return;
    }
    const secret = await password.request();
    if (secret === null || !alive.current) return;
    setBusy(true);
    try {
      const next = await setBuddyTrust(accountId, flow.peer, !revoke, secret);
      if (!alive.current || backupBuddyStore.getState().accountId !== accountId) return;
      applyBackupBuddyStatus(accountId, next.status);
      const notice = backupTrustNotice(next.outcome);
      if (notice === null) {
        toast.show({ tone: "positive", title: revoke ? text.stopped : text.done });
      } else {
        toast.show({ tone: "info", title: text[notice] });
      }
    } catch (error) {
      if (alive.current) {
        toast.show({
          tone: "danger",
          title: text.failed,
          description: commandErrorMessage(locale, commandErrorCode(error)),
        });
        void refreshBackupBuddies().catch(() => {});
      }
    } finally {
      if (alive.current) setBusy(false);
    }
  }
  return (
    <>
      <HubDialog
        open
        onClose={close}
        title={text.title}
        closeLabel={messages.common.close}
        size="sm"
        contentProps={{ "data-backup-buddy-flow": flow.peer }}
        morphFrom={flow.origin}
        dismissLocked={busy}
        footer={
          <HubButton
            variant="primary"
            data-backup-buddy-action=""
            state={Boolean(busy) ? "busy" : "idle"}
            disabled={busy || !status || !friend}
            onClick={() => void change()}
          >
            {buddy?.trusted ? text.stop : text.action(flow.name)}
          </HubButton>
        }
      >
        <div className="backup-buddy-flow">
          <ShieldCheck size={32} aria-hidden="true" />
          <strong data-user-text="" dir="auto">
            {flow.name}
          </strong>
          <p data-backup-buddy-state={buddyProtection(buddy)}>
            {text.states[buddyProtection(buddy)](flow.name)}
          </p>
          <p>{text.benefit}</p>
          {!status?.enabled && <p>{text.enable}</p>}
          {!friend && <p>{text.notFriend}</p>}
        </div>
      </HubDialog>
      {password.prompt}
    </>
  );
}
