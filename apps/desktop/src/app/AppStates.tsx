import { restartWithInboxCleanup } from "./bootstrap/startFresh";
import { discardInbox } from "./notifications/inboxStore";
// The startup states in the pre-product frame (design-system 10.14):
// loading (the look's stage with the wordmark and a spinner, no card, shown
// only after 300 ms so a fast start never flashes it), the startup error
// card (a title per code, the explanation, the diagnostic code, Retry and
// Save logs, none of which a schema reset offers, and for a damaged store the
// typed-confirmed move of the data aside), and the account recovery gate with
// the health row above it.

import { useCallback, useEffect, useState } from "react";

import {
  commandErrorCode,
  moveDataAsideAndRestart,
  observeStartupPhase,
  recoverDataAndRestart,
} from "../bridge/backend";
import type { AccountSlotEntry } from "../bridge/accountsBridge";
import { AccountChoiceMenu } from "../features/accounts/AccountChoiceMenu";
import { AccountPicker } from "../features/accounts/AccountPicker";
import { removeAccount, switchToAccount } from "../features/accounts/accountActions";
import { loadAccounts, useAccounts } from "../features/accounts/accountsStore";
import { safeDiagnosticCode } from "../features/feedback/feedbackModel";
import type { OnboardingStage } from "../features/onboarding/model/deriveStage";
import { OnboardingCard } from "../features/onboarding/OnboardingCard";
import { AccountRecoveryGate } from "../features/recovery/AccountRecoveryGate";
import { DATA_EXPORT_CODES, dataExportNotice, runDataExport } from "../features/recovery/dataExport";
import { diagnosticsReport, readDiagnostics } from "../features/settings/diagnosticsModel";
import { runSaveLogs, saveLogsNotice } from "../features/settings/saveLogs";
import { useI18n } from "../i18n/I18nProvider";
import type { MessageCatalog } from "../i18n/types";
import { presentCommandError } from "../i18n/commandErrors";
import { useSingleFlight } from "../shared/hooks/singleFlight";
import { isMobileRuntime } from "../shared/platform/mobileRuntime";
import { AlertIcon } from "../shared/ui/icons/HubIcons";
import type { ConfirmActionResult } from "../shared/ui/overlay/confirmQueue";
import { toast } from "../shared/ui/overlay/toast";
import { useConfirm } from "../shared/ui/overlay/useConfirm";
import { HubButton, type HubButtonState } from "../shared/ui/primitive/HubButton";
import { HubLoading } from "../shared/ui/primitive/HubLoading";
import { HubStatus } from "../shared/ui/primitive/HubStatus";
import { HubVisuallyHidden } from "../shared/ui/primitive/HubVisuallyHidden";
import { useCanonicalStore, type LoadState } from "../state/canonical/canonicalStore";
import {
  clearRecoveryOfferPending,
  markRecoveryOfferPending,
} from "./recoveryOfferSignal";

/** The loading state waits this long before it shows (design-system 10.14). */
const LOADING_SHOW_DELAY_MS = 300;

export function AppContent({
  state,
  onboardingStage,
  onRetry,
  onRefresh,
  accounts,
}: {
  state: LoadState;
  onboardingStage: OnboardingStage;
  onRetry(): void;
  onRefresh(): Promise<void>;
  /** The registry rows, when the caller already holds them (the markup tests); else read here. */
  accounts?: readonly AccountSlotEntry[] | null;
}) {
  if (state.kind === "loading") {
    return <LoadingState />;
  }
  if (state.kind === "error") {
    // A start with no single account to open shows the picker, not a failure screen.
    if (state.code === "account_no_open") return <AccountPicker accounts={accounts} />;
    return <ErrorState key={state.code} code={state.code} onRetry={onRetry} accounts={accounts} />;
  }
  if (onboardingStage.kind !== "account_recovery") return null;
  return (
    <AccountRecoveryGate
      account={onboardingStage.account}
      onRefresh={onRefresh}
      health={state.snapshot.backend.contentStorageDegraded ? <StorageDegraded /> : undefined}
    />
  );
}

function LoadingState() {
  const { messages } = useI18n();
  const [shown, setShown] = useState(false);
  const [optimizing, setOptimizing] = useState(false);
  useEffect(() => observeStartupPhase(setOptimizing), []);
  useEffect(() => {
    const timer = window.setTimeout(() => setShown(true), LOADING_SHOW_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, []);
  if (!shown) {
    return <HubVisuallyHidden as="span" role="status" aria-busy="true">{messages.common.loading}</HubVisuallyHidden>;
  }
  return (
    <HubLoading
      size="screen"
      label={messages.common.loading}
      step={optimizing ? messages.app.optimizingStorage : messages.app.appOpening}
    />
  );
}

function startupCopy(code: string, messages: MessageCatalog): { title: string; detail: string | null } {
  const text = messages.recovery;
  switch (code) {
    case "account_duplicate_on_device":
      return { title: messages.accounts.duplicate, detail: null };
    case "account_switch_drain_timeout":
      return { title: messages.accounts.status.busy, detail: null };
    case "store_schema_reset_required":
      return { title: text.startupSchemaTitle, detail: messages.app.schemaResetRequired };
    case "store_unavailable":
      return { title: text.startupStoreTitle, detail: messages.app.localDataUnavailable };
    case "store_io_failed":
      return { title: text.startupIoTitle, detail: text.startupIoDetail };
    case "store_busy":
      return { title: text.startupBusyTitle, detail: text.startupBusyDetail };
    case "store_disk_full":
      return { title: text.startupDiskFullTitle, detail: text.startupDiskFullDetail };
    case "store_corrupt":
      return { title: text.startupCorruptTitle, detail: text.startupCorruptDetail };
    case "pairing_journal_failed":
      return { title: text.startupPairingTitle, detail: text.startupPairingDetail };
    case "store_open_failed":
      return { title: text.startupOpenTitle, detail: text.startupOpenDetail };
    case "keystore_unavailable":
      return { title: text.startupKeystoreTitle, detail: text.startupKeystoreDetail };
    case "keystore_unavailable_persistent":
      return {
        title: text.startupKeystorePersistentTitle,
        detail: text.startupKeystorePersistentDetail,
      };
    case "store_needs_newer_app":
      return { title: text.startupNewerAppTitle, detail: text.startupNewerAppDetail };
    case "deadhand_wipe_unfinished":
      return { title: text.startupWipeTitle, detail: text.startupWipeDetail };
    case "startup_fresh_start_unavailable":
      return {
        title: text.startupFreshUnavailableTitle,
        detail: text.startupFreshUnavailableDetail,
      };
    case "startup_fresh_start_failed":
      return { title: text.startupFreshFailedTitle, detail: text.startupFreshFailedDetail };
    default:
      return { title: text.startupBackendTitle, detail: messages.app.backendUnavailable };
  }
}

/** The failures only a fresh store gets past: the screen offers to move the data aside. */
const FRESH_START_CODES: ReadonlySet<string> = new Set([
  "store_schema_reset_required",
  "store_io_failed",
  "store_corrupt",
  "pairing_journal_failed",
  "store_open_failed",
  "keystore_unavailable_persistent",
]);

/**
 * Data a newer build may have written, or a keychain that keeps refusing: the normal typed
 * confirmation is preceded by one more warning, so Start fresh is never a single click here.
 */
const SECOND_CONFIRMATION_CODES: ReadonlySet<string> = new Set([
  "keystore_unavailable_persistent",
]);

export function ErrorState({ code, onRetry, accounts: given }: {
  code: string;
  onRetry(): void;
  accounts?: readonly AccountSlotEntry[] | null;
}) {
  const { messages, locale } = useI18n();
  const confirm = useConfirm();
  const [retrying, setRetrying] = useState(false);
  const [recovering, setRecovering] = useState(false);
  const [saveState, setSaveState] = useState<HubButtonState>("idle");
  const [exportState, setExportState] = useState<HubButtonState>("idle");
  // Any new startup answer (the same failure again included) ends the busy state.
  const load = useCanonicalStore((state) => state.loadState);
  useEffect(() => {
    setRetrying(false);
    setRecovering(false);
  }, [load]);
  const stored = useAccounts();
  const entries = given ?? stored.entries;
  const accountText = messages.accounts;
  useEffect(() => {
    if (given === undefined) void loadAccounts();
  }, [given]);
  const activeAccount = (entries ?? []).find((entry) => entry.active) ?? null;
  const otherAccounts = (entries ?? []).filter((entry) => !entry.active);
  const duplicate = code === "account_duplicate_on_device";
  const drainTimeout = code === "account_switch_drain_timeout";
  const diagnosticCode = safeDiagnosticCode(code);
  const schema = code === "store_schema_reset_required";
  const known = [
    "store_schema_reset_required",
    "store_unavailable",
    "store_io_failed",
    "store_busy",
    "store_disk_full",
    "store_corrupt",
    "pairing_journal_failed",
    "store_open_failed",
    "backend_unavailable",
    "keystore_unavailable",
    "keystore_unavailable_persistent",
    "store_needs_newer_app",
    "deadhand_wipe_unfinished",
    "startup_fresh_start_unavailable",
    "startup_fresh_start_failed",
    "account_duplicate_on_device",
    "account_switch_drain_timeout",
  ].includes(code);
  const { title, detail } = known
    ? startupCopy(code, messages)
    : {
        title: messages.app.startupFailureTitle,
        detail: presentCommandError(locale, code).message,
      };
  // The logs hold the full open error (`startup_recovery.rs`); the parts of the report that need
  // the open state say they could not be read.
  const saveLogs = useSingleFlight(
    useCallback(async () => {
      setSaveState("busy");
      try {
        const result = await runSaveLogs(async () => diagnosticsReport(await readDiagnostics([])), messages.common.fileFilters.text);
        const notice = saveLogsNotice(result, messages.diagnostics);
        if (notice !== null) toast.show(notice);
      } finally {
        setSaveState("idle");
      }
    }, [messages.diagnostics]),
  );
  const text = messages.recovery;
  const exportData = useSingleFlight(
    useCallback(async () => {
      setExportState("busy");
      try {
        const notice = dataExportNotice(await runDataExport(), messages.recovery);
        if (notice !== null) toast.show(notice);
      } finally {
        setExportState("idle");
      }
    }, [messages.recovery]),
  );
  const recoverData = async () => {
    setRecovering(true);
    // The fresh start reads this flag to offer the recovery; a refused move clears it again.
    markRecoveryOfferPending();
    try {
      await recoverDataAndRestart();
    } catch (error) {
      clearRecoveryOfferPending();
      toast.show({
        tone: "danger",
        title: messages.recovery.recoverDataFailed(commandErrorCode(error)),
      });
      setRecovering(false);
    }
  };
  // Data from a newer build keeps Update first: Recover moves it aside and only reads what this
  // version understands, so it asks once before doing that.
  const recoverNewerData = () => {
    void confirm({
      title: text.recoverNewerConfirmTitle,
      description: text.recoverNewerConfirmDetail,
      confirmLabel: text.recoverNewerConfirm,
      cancelLabel: messages.common.cancel,
    }).then((answer) => {
      if (answer.status === "confirmed") void recoverData();
    });
  };
  const startFresh = async () => {
    if (SECOND_CONFIRMATION_CODES.has(code)) {
      const first = await confirm({
        title:
          code === "keystore_unavailable_persistent"
            ? text.freshStartKeystoreWarningTitle
            : text.freshStartNewerWarningTitle,
        description:
          code === "keystore_unavailable_persistent"
            ? text.freshStartKeystoreWarningDetail
            : text.freshStartNewerWarningDetail,
        confirmLabel: text.freshStartWarningContinue,
        cancelLabel: messages.common.cancel,
        tone: "danger",
      });
      if (first.status !== "confirmed") return;
    }
    void confirm({
      title: text.freshStartTitle,
      description: text.freshStartDetail,
      confirmLabel: text.freshStartConfirm,
      tone: "danger",
      typeToConfirm: {
        expected: text.freshStartWord,
        prompt: text.freshStartTypePrompt(text.freshStartWord),
      },
      // The app restarts once the folder moved; a refusal shows in the dialog.
      action: async (): Promise<ConfirmActionResult<void>> => {
        try {
          await restartWithInboxCleanup(moveDataAsideAndRestart, discardInbox);
          return { ok: true };
        } catch (error) {
          return { ok: false, message: text.freshStartFailed(commandErrorCode(error)) };
        }
      },
    });
  };
  const canMoveAside = FRESH_START_CODES.has(code);
  // A full or failing disk: the data is probably fine, so Retry leads, the data can be copied out
  // first, and moving it aside stays last.
  const diskTrouble = DATA_EXPORT_CODES.has(code);
  const canExport = diskTrouble && !isMobileRuntime();
  const canRecover = canMoveAside || code === "store_needs_newer_app";
  const recoverButton = (
    <>
      {/* Another build's schema stays refused however often it is opened again. */}
      {canRecover ? (
        <HubButton
          variant={canMoveAside && !diskTrouble ? "primary" : "secondary"}
          size="lg"
          state={Boolean(recovering) ? "busy" : "idle"}
          onClick={canMoveAside ? () => void recoverData() : recoverNewerData}
        >
          {text.recoverData}
        </HubButton>
      ) : null}
    </>
  );
  const retryButton = (
    <>
      {!schema && !duplicate && (
        <HubButton
          variant={(canMoveAside && !diskTrouble) || drainTimeout ? "secondary" : "primary"}
          size="lg"
          state={Boolean(retrying) ? "busy" : "idle"}
          onClick={() => {
            setRetrying(true);
            onRetry();
          }}
        >
          {messages.common.retry}
        </HubButton>
      )}
    </>
  );
  return (
    <OnboardingCard
      title={title}
      lead={
        <>
          {detail !== null ? <p>{detail}</p> : null}
          {diskTrouble ? <p>{text.exportDataHint}</p> : null}
          {canMoveAside && !diskTrouble ? <p>{text.recoverDataDetail}</p> : null}
        </>
      }
      feedback={
        <p
          data-scope="onboarding"
          data-part="code"
          data-type="micro"
          data-selectable=""
          className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-code"
        >
          {messages.app.diagnosticCode(diagnosticCode)}
        </p>
      }
      actions={
        <>
          {diskTrouble ? retryButton : recoverButton}
          {diskTrouble ? null : retryButton}
          {canExport && (
            <HubButton
              variant="secondary"
              size="lg"
              state={exportState}
              onClick={() => void exportData()}
            >
              {text.exportData}
            </HubButton>
          )}
          {diskTrouble ? recoverButton : null}
          {otherAccounts.length > 0 && (
            <AccountChoiceMenu
              label={accountText.startup.other}
              entries={otherAccounts}
              text={accountText}
              variant="secondary"
              onSelect={(entry) => void switchToAccount(entry, confirm, accountText, locale)}
            />
          )}
          <HubButton
            variant="secondary"
            size="lg"
            state={saveState}
            onClick={() => void saveLogs()}
          >
            {messages.diagnostics.saveLogs}
          </HubButton>
          {canMoveAside && (
            <HubButton variant="danger" size="lg" disabled={recovering} onClick={startFresh}>
              {messages.recovery.freshStart}
            </HubButton>
          )}
          {activeAccount !== null && (
            <HubButton
              variant="danger"
              size="lg"
              data-account-remove=""
              onClick={() => void removeAccount(activeAccount, confirm, accountText, locale)}
            >
              {accountText.startup.remove}
            </HubButton>
          )}
        </>
      }
    >
      <span
        data-scope="startup"
        data-part="error-mark"
        aria-hidden="true"
        className="hub-has-scope hub-scope-startup hub-has-part hub-part-error-mark"
      >
        <AlertIcon size={28} />
      </span>
    </OnboardingCard>
  );
}

/**
 * The health row's one state a pre-product card can still meet: an account
 * in recovery reports no connection status, only degraded content storage.
 */
function StorageDegraded() {
  const { messages } = useI18n();
  return (
    <HubStatus variant="warning" icon={<AlertIcon aria-hidden="true" size={16} />} role="status">
      {messages.app.contentStorageDegraded}
    </HubStatus>
  );
}
