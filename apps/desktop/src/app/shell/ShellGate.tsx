import { RefreshCw } from "lucide-react";
import { useEffect, useState, type ReactNode } from "react";
import { RouterProvider } from "react-router/dom";

import type {
  AccountBackupResponse,
  AppSnapshot,
} from "../../bridge/backend";
import { BackupFlow } from "../../features/onboarding/BackupFlow";
import { useI18n } from "../../i18n/I18nProvider";
import type { LoadState } from "../../state/canonical/canonicalStore";
import { AppContent, BackupResumeState } from "../AppStates";
import { useSnapshotCoordinator } from "../bootstrap/SnapshotOwner";
import { activateProductAccount, productRouter } from "../router/router";

interface ShellGateProps {
  state: LoadState;
  backupWords: string | null;
  pendingBackupAccount: string | null;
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
  pendingBackupAccount,
  backupResumeLoading,
  backupResumeError,
  onRetryBackup,
  onCompleteBackup,
  onCreated,
  onImported,
}: ShellGateProps) {
  const coordinator = useSnapshotCoordinator();

  if (backupWords !== null) {
    return (
      <GateFrame refreshDisabled>
        <div className="workspace onboarding-workspace">
          <BackupFlow words={backupWords} onComplete={onCompleteBackup} />
        </div>
      </GateFrame>
    );
  }

  if (pendingBackupAccount !== null) {
    return (
      <GateFrame refreshDisabled>
        <BackupResumeState
          loading={backupResumeLoading || backupResumeError === null}
          onRetry={() => onRetryBackup(pendingBackupAccount)}
        />
      </GateFrame>
    );
  }

  if (
    state.kind === "ready" &&
    state.snapshot.account.state === "ready" &&
    !state.snapshot.account.backupPending
  ) {
    return <ProductRouterGate accountId={state.snapshot.account.accountId} />;
  }

  return (
    <GateFrame refreshDisabled={state.kind !== "ready"}>
      <AppContent
        state={state}
        onRetry={() => void coordinator.retryStartup()}
        onRefresh={() => coordinator.refresh()}
        onCreated={onCreated}
        onImported={onImported}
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
