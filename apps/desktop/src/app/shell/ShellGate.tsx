import { RefreshCw } from "lucide-react";
import { useEffect, useState, type ReactNode } from "react";
import { RouterProvider } from "react-router/dom";

import type {
  AccountBackupResponse,
  AppSnapshot,
} from "../../bridge/backend";
import { BackupFlow } from "../../features/onboarding/BackupFlow";
import { deriveOnboardingStage } from "../../features/onboarding/model/deriveStage";
import { useI18n } from "../../i18n/I18nProvider";
import type { LoadState } from "../../state/canonical/canonicalStore";
import { AppContent, BackupResumeState } from "../AppStates";
import { useSnapshotCoordinator } from "../bootstrap/SnapshotOwner";
import { activateProductAccount, productRouter } from "../router/router";

interface ShellGateProps {
  state: LoadState;
  backupWords: string | null;
  backupSessionAccountId: string | null;
  backupResumeLoading: boolean;
  backupResumeError: string | null;
  onRetryBackup(accountId: string): void;
  onCompleteBackup(verificationWords: string[]): Promise<void>;
  onCreated(response: AccountBackupResponse): void;
  onImported(snapshot: AppSnapshot): void;
}

export function ShellGate({
  state,
  backupWords,
  backupSessionAccountId,
  backupResumeLoading,
  backupResumeError,
  onRetryBackup,
  onCompleteBackup,
  onCreated,
  onImported,
}: ShellGateProps) {
  const coordinator = useSnapshotCoordinator();
  const [entrySubstep, setEntrySubstep] = useState<"entry" | "import">(
    "entry",
  );
  const stage = deriveOnboardingStage(state, {
    entrySubstep,
    backupSessionAccountId:
      backupWords === null ? null : backupSessionAccountId,
  });

  if (stage.kind === "backup_reveal" && backupWords !== null) {
    return (
      <GateFrame refreshDisabled>
        <div className="workspace onboarding-workspace">
          <BackupFlow words={backupWords} onComplete={onCompleteBackup} />
        </div>
      </GateFrame>
    );
  }

  if (stage.kind === "backup_resume") {
    return (
      <GateFrame refreshDisabled>
        <BackupResumeState
          loading={backupResumeLoading || backupResumeError === null}
          onRetry={() => onRetryBackup(stage.accountId)}
        />
      </GateFrame>
    );
  }

  if (stage.kind === "product") {
    return <ProductRouterGate accountId={stage.accountId} />;
  }

  return (
    <GateFrame refreshDisabled={state.kind !== "ready"}>
      <AppContent
        state={state}
        onboardingStage={stage}
        onRetry={() => void coordinator.retryStartup()}
        onRefresh={() => coordinator.refresh()}
        onCreated={onCreated}
        onImported={onImported}
        onSelectImport={() => setEntrySubstep("import")}
        onReturnToEntry={() => setEntrySubstep("entry")}
      />
    </GateFrame>
  );
}

function ProductRouterGate({ accountId }: { accountId: string }) {
  const { messages } = useI18n();
  const [activeAccountId, setActiveAccountId] = useState<string | null>(null);

  useEffect(() => {
    let current = true;
    setActiveAccountId(null);
    void activateProductAccount(accountId).then(() => {
      if (current) setActiveAccountId(accountId);
    });
    return () => {
      current = false;
    };
  }, [accountId]);

  if (activeAccountId !== accountId) {
    return (
      <main className="shell">
        <section className="content" aria-live="polite">
          <div className="status-panel">
            <span className="spinner" aria-hidden="true" />
            <p>{messages.app.appOpening}</p>
          </div>
        </section>
      </main>
    );
  }

  return <RouterProvider router={productRouter} />;
}

function GateFrame({
  children,
  refreshDisabled = false,
}: {
  children: ReactNode;
  refreshDisabled?: boolean;
}) {
  const { messages } = useI18n();
  const coordinator = useSnapshotCoordinator();
  return (
    <main className="shell">
      <header className="topbar">
        <strong className="brand">{messages.common.appName}</strong>
        <div className="topbar-actions">
          <button
            className="icon-button"
            type="button"
            onClick={() => void coordinator.refresh()}
            aria-label={messages.app.refreshStatus}
            title={messages.app.refreshStatus}
            disabled={refreshDisabled}
          >
            <RefreshCw aria-hidden="true" size={18} />
          </button>
        </div>
      </header>
      <section className="content" aria-live="polite">
        {children}
      </section>
    </main>
  );
}
