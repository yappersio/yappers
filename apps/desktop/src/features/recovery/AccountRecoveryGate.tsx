// Account recovery (design-system 10.14): this device needs recovery. The
// card says what is blocked, shows a failed refresh with its diagnostic
// code, and offers Refresh (busy while it runs, one request per account
// generation). A restore that installed nothing also offers Start over, which
// asks first. During a restore a backup file can be added; it is imported once
// the restore finishes (P-ACCOUNT-BACKUP). Entering the gate resets the utility
// and feedback stores, so nothing from the account's normal session lingers.

import { RefreshCw } from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";

import { abandonAccountRestore, commandErrorCode, type AccountSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import type { ConfirmActionResult } from "../../shared/ui/overlay/confirmQueue";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { feedbackStore } from "../../state/utility/feedbackStore";
import { utilityStore } from "../../state/utility/utilityStore";
import { safeDiagnosticCode } from "../feedback/feedbackModel";
import { createTargetRequestCoordinator } from "../feedback/targetRequestCoordinator";
import { OnboardingCard } from "../onboarding/OnboardingCard";
import { resolveRestoreAccountBackupSelection, stageRestoreAccountBackup, type RestoreBackupStageResult } from "../settings/accountStateExport";

type RecoveryAccount = Extract<AccountSnapshot, { state: "recovery_required" }>;

export function AccountRecoveryGate({
  account,
  onRefresh,
  health,
}: {
  account: RecoveryAccount;
  onRefresh(): Promise<void>;
  /** The health row (degraded storage), shown above the explanation when present. */
  health?: ReactNode;
}) {
  const { messages, localeTag } = useI18n();
  const copy = messages.recovery;
  const restore = account.restoreStatus ?? null;
  const confirm = useConfirm();
  // Authorizing and activating may install authority, which no longer starts over.
  const canStartOver =
    restore !== null && restore.phase !== "authorizing_device" && restore.phase !== "activating";
  const refreshState = useCanonicalStore((state) => state.refreshState);
  const requests = useRef(createTargetRequestCoordinator());
  const [refreshing, setRefreshing] = useState(false);
  const [backupFile, setBackupFile] = useState<Extract<RestoreBackupStageResult, { kind: "staged" | "kept_newest" | "failed" }> | null>(null);
  const [addingBackup, setAddingBackup] = useState(false);
  const currentTarget = useRef("");
  const olderSelection = useRef<{ id: string; targetKey: string } | null>(null);
  const restoreKey = restore === null ? "" : JSON.stringify(restore.binding);
  const target = {
    targetId: restoreKey || account.accountId || "unbound-account",
    generation: account.deviceGeneration ?? 0,
  };
  // Retry/progress counters may change while the picker is open; ownership is the account,
  // local restore device and native session, not the current retry attempt.
  const backupTargetKey = restore === null ? "" : JSON.stringify([
    restore.binding.accountId, restore.binding.localDeviceId,
    restore.binding.localDeviceGeneration, restore.binding.sessionId,
  ]);
  currentTarget.current = backupTargetKey;

  useEffect(() => {
    utilityStore.getState().reset();
    feedbackStore.getState().reset();
    requests.current.activate(target);
    return () => requests.current.activate(null);
  }, [account.accountId, account.deviceGeneration, restoreKey]);

  useEffect(() => {
    currentTarget.current = backupTargetKey;
    setBackupFile(null);
    setAddingBackup(false);
    return () => {
      if (currentTarget.current === backupTargetKey) currentTarget.current = "";
      if (olderSelection.current?.targetKey === backupTargetKey) {
        void resolveRestoreAccountBackupSelection(olderSelection.current.id, false);
        olderSelection.current = null;
      }
    };
  }, [backupTargetKey]);

  async function refresh() {
    setRefreshing(true);
    try {
      await requests.current.run(target, onRefresh, () => {});
      setRefreshing(requests.current.isInFlight(target));
    } catch {
      setRefreshing(false);
    }
  }

  async function addBackupFile() {
    if (restore === null || addingBackup) return;
    const key = backupTargetKey;
    const isCurrent = () => currentTarget.current === key;
    setAddingBackup(true);
    setBackupFile(null);
    try {
      let result = await stageRestoreAccountBackup(restore.binding.accountId);
      if (!isCurrent()) {
        if (result.kind === "older") void resolveRestoreAccountBackupSelection(result.selectionId, false);
        return;
      }
      if (result.kind === "older") {
        const selected = result;
        olderSelection.current = { id: selected.selectionId, targetKey: key };
        const modified = selected.modifiedAtMs === null ? copy.restoreBackupDateUnknown
          : new Intl.DateTimeFormat(localeTag, { dateStyle: "medium", timeStyle: "short" }).format(selected.modifiedAtMs);
        const confirmed = await confirm<RestoreBackupStageResult>({
          title: copy.restoreBackupOlderTitle,
          description: copy.restoreBackupOlderDetail,
          details: copy.restoreBackupFileDetail(selected.fileName, modified),
          confirmLabel: copy.restoreBackupUseOlder,
          cancelLabel: copy.restoreBackupKeepNewest,
          tone: "danger",
          initialFocus: "cancel",
          target: { key, isCurrent },
          action: async () => {
            const choice = await resolveRestoreAccountBackupSelection(selected.selectionId, true);
            return choice.kind === "failed" ? { ok: false, message: copy.restoreBackupFailed(choice.code) } : { ok: true, value: choice };
          },
        });
        if (olderSelection.current?.id === selected.selectionId) olderSelection.current = null;
        if (confirmed.status === "confirmed" && confirmed.value !== undefined) result = confirmed.value;
        else result = await resolveRestoreAccountBackupSelection(selected.selectionId, false);
      }
      if (isCurrent() && result.kind !== "cancelled" && result.kind !== "older") setBackupFile(result);
    } finally {
      if (isCurrent()) setAddingBackup(false);
    }
  }

  function startOver() {
    void confirm({
      title: copy.startOverTitle,
      description: copy.startOverDetail,
      confirmLabel: copy.startOver,
      tone: "danger",
      // The device returns to onboarding once the restore is dropped; a refusal shows here.
      action: async (): Promise<ConfirmActionResult<void>> => {
        try {
          await abandonAccountRestore();
          return { ok: true };
        } catch (error) {
          return { ok: false, message: copy.startOverFailed(commandErrorCode(error)) };
        }
      },
    });
  }

  return (
    <OnboardingCard
      title={restore === null ? copy.accountRequired : restore.phase === "incomplete" ? copy.restoreIncomplete : copy.restoreTitle}
      lead={restore === null ? <p>{copy.accountDetail}</p> : (
        <div role="status" aria-live="polite" aria-atomic="true">
          <p>{copy.restoreReason(restore.reason)}</p>
          <p>{restore.retrying ? copy.restoreRetrying : copy.restorePaused}</p>
          {restore.reason === "history_not_found" ? <p>{copy.startOverHint}</p> : null}
        </div>
      )}
      feedback={
        refreshState.kind === "error" ? (
          <HubCallout tone="danger" title={copy.refreshFailed} role="alert">
            <span data-scope="onboarding" data-part="code" data-type="micro"
              className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-code"
            >
              {messages.feedback.diagnosticCode(safeDiagnosticCode(refreshState.code))}
            </span>
          </HubCallout>
        ) : undefined
      }
      feedbackLines={3}
      actions={
        <>
          <HubButton
            variant="primary"
            size="lg"
            icon={<RefreshCw aria-hidden="true" size={18} />}
            busy={refreshing}
            onClick={() => void refresh()}
          >
            {copy.refresh}
          </HubButton>
          {restore !== null ? (
            <HubButton variant="secondary" size="lg" busy={addingBackup} onClick={() => void addBackupFile()}>
              {copy.restoreAddBackup}
            </HubButton>
          ) : null}
          {canStartOver ? (
            <HubButton variant="secondary" size="lg" onClick={startOver}>
              {copy.startOver}
            </HubButton>
          ) : null}
        </>
      }
    >
      {health !== undefined ? (
        <div data-scope="onboarding" data-part="health"
          className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-health"
        >
          {health}
        </div>
      ) : null}
      <p data-scope="onboarding" data-part="note" data-type="body"
        className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-note"
      >
        {copy.normalActionsBlocked}
      </p>
      {restore !== null ? (
        <p data-scope="onboarding" data-part="note" data-type="body"
          className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-note"
        >
          {copy.restoreBackupWarning}
          {" "}{copy.restoreBackupNewestDefault}
        </p>
      ) : null}
      {backupFile !== null ? (
        <HubCallout tone={backupFile.kind === "failed" ? "danger" : "positive"}
          role={backupFile.kind === "failed" ? "alert" : "status"}
          title={backupFile.kind === "failed" ? copy.restoreBackupFailed(backupFile.code)
            : backupFile.kind === "kept_newest" ? copy.restoreBackupNewestKept : copy.restoreBackupAdded}
        />
      ) : null}
    </OnboardingCard>
  );
}
