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
import { HubInfoTip } from "../../shared/ui/primitive/HubInfoTip";
import { HubStatusStage } from "../../shared/ui/overlay/HubStatusDialog";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { feedbackStore } from "../../state/utility/feedbackStore";
import { utilityStore } from "../../state/utility/utilityStore";
import { createTargetRequestCoordinator } from "../feedback/targetRequestCoordinator";
import { OnboardingCard } from "../onboarding/OnboardingCard";
import { forgetStartedEmpty, peekRecoverySource, rememberStartedEmpty } from "./recoverySource";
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
  const startEmpty = restore?.startEmpty === true;
  const confirm = useConfirm();
  // Authorizing and activating may install authority, which no longer starts over.
  const canStartOver =
    restore !== null && restore.phase !== "authorizing_device" && restore.phase !== "activating"
    && (!startEmpty || restore.phase === "incomplete");
  const refreshState = useCanonicalStore((state) => state.refreshState);
  const requests = useRef(createTargetRequestCoordinator());
  const [refreshing, setRefreshing] = useState(false);
  const [backupFile, setBackupFile] = useState<Extract<RestoreBackupStageResult, { kind: "staged" | "kept_newest" | "failed" }> | null>(null);
  const [addingBackup, setAddingBackup] = useState(false);
  const fileSourceOpened = useRef(false);
  const currentTarget = useRef("");
  const olderSelection = useRef<{ id: string; targetKey: string } | null>(null);

  // #179: a reload during the restore keeps the account's Start empty choice for this window.
  useEffect(() => {
    if (startEmpty && account.accountId !== null) rememberStartedEmpty(account.accountId);
  }, [account.accountId, startEmpty]);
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
      let result = await stageRestoreAccountBackup(restore.binding.accountId, messages.common.fileFilters.backup);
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

  // #179: the source step's "I have a backup file" opens the picker as the gate appears. The
  // backend stages it now and imports it once the restore finishes; peek leaves the source for the
  // restore owner, which must not also open the friend ask.
  useEffect(() => {
    if (fileSourceOpened.current || restore === null || account.accountId === null) return;
    if (peekRecoverySource(account.accountId) !== "file") return;
    fileSourceOpened.current = true;
    void addBackupFile();
  }, [account.accountId, restore === null]);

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
          forgetStartedEmpty();
          return { ok: true };
        } catch (error) {
          return { ok: false, message: copy.startOverFailed(commandErrorCode(error)) };
        }
      },
    });
  }

  const chosenSource = account.accountId === null ? null : peekRecoverySource(account.accountId);
  const step = restore === null ? "" : startEmpty && restore.phase !== "incomplete" ? copy.restoreStartingEmpty
    : chosenSource === "friend" && restore.phase !== "incomplete"
    ? copy.restoreWaitingForFriend
    : restore.phase === "pending"
      ? copy.restorePhasePending
      : restore.phase === "fetching_history" ? copy.restorePhaseFetching
        : restore.phase === "authorizing_device" ? copy.restorePhaseAuthorizing
          : restore.phase === "activating" ? copy.restorePhaseActivating
            : [
              copy.restoreReason(restore.reason),
              restore.retrying ? copy.restoreRetrying : copy.restorePaused,
            ].join(" ");
  const result = restore === null ? copy.accountDetail
    : backupFile === null ? null
      : backupFile.kind === "failed" ? copy.restoreBackupFailed(backupFile.code)
        : backupFile.kind === "kept_newest" ? copy.restoreBackupNewestKept : copy.restoreBackupAdded;
  const details = restore === null ? undefined : (
    <>
      <span>{copy.normalActionsBlocked}</span>{" "}
      <span>{copy.restoreBackupWarning} {copy.restoreBackupNewestDefault}</span>
      {restore.reason === "history_not_found" && <> <span>{copy.startOverHint}</span></>}
      {health !== undefined && <> {health}</>}
    </>
  );

  return (
    <OnboardingCard
      title={restore === null ? copy.accountRequired : restore.phase === "incomplete" ? copy.restoreIncomplete : copy.restoreTitle}
      feedback={
        refreshState.kind === "error" ? (
          <HubCallout tone="danger" title={copy.refreshFailed} role="alert">
            <span data-scope="onboarding" data-part="code" data-type="micro"
              className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-code"
            >
              {copy.restoreBackupFailed(refreshState.code)}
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
            state={Boolean(refreshing) ? "busy" : "idle"}
            onClick={() => void refresh()}
          >
            {copy.refresh}
          </HubButton>
          {restore !== null ? (
            <HubButton variant="secondary" size="lg" state={Boolean(addingBackup) ? "busy" : "idle"} onClick={() => void addBackupFile()}>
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
      <div data-scope="onboarding" data-part="status"
        className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-status"
      >
        {details !== undefined && <HubInfoTip label={messages.common.details}>{details}</HubInfoTip>}
        <HubStatusStage step={step} result={result} />
      </div>
    </OnboardingCard>
  );
}
