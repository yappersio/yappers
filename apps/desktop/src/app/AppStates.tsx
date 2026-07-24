import { CircleAlert } from "lucide-react";

import type {
  AccountBackupResponse,
  AppSnapshot,
  JoinerPairingSnapshot,
} from "../bridge/backend";
import { Onboarding } from "../features/onboarding/Onboarding";
import {
  isUninitializedOnboardingStage,
  type OnboardingStage,
} from "../features/onboarding/model/deriveStage";
import { AccountRecoveryGate } from "../features/recovery/AccountRecoveryGate";
import { useI18n } from "../i18n/I18nProvider";
import { SolidSurface } from "../shared/ui/material/Surfaces";
import { HubButton } from "../shared/ui/primitive/HubButton";
import { HubStatus } from "../shared/ui/primitive/HubStatus";
import type { LoadState } from "../state/canonical/canonicalStore";
import { coarseNetworkState } from "./shell/GlobalStatusEdge";

export function AppContent({
  state,
  onboardingStage,
  onRetry,
  onRefresh,
  onCreated,
  onImported,
  onSelectImport,
  onReturnToEntry,
}: {
  state: LoadState;
  onboardingStage: OnboardingStage;
  onRetry(): void;
  onRefresh(): Promise<void>;
  onCreated(response: AccountBackupResponse): void;
  onImported(snapshot: AppSnapshot): void;
  onSelectImport(): void;
  onReturnToEntry(): void;
}) {
  if (state.kind === "loading") {
    return <LoadingState />;
  }
  if (state.kind === "error") {
    return <ErrorState code={state.code} onRetry={onRetry} />;
  }
  return (
    <ReadyState
      snapshot={state.snapshot}
      onboardingStage={onboardingStage}
      onRefresh={onRefresh}
      onCreated={onCreated}
      onImported={onImported}
      onSelectImport={onSelectImport}
      onReturnToEntry={onReturnToEntry}
    />
  );
}

export function BackupResumeState({
  loading,
  onRetry,
}: {
  loading: boolean;
  onRetry(): void;
}) {
  const { messages } = useI18n();
  if (loading) {
    return (
      <div className="status-panel">
        <span className="spinner" aria-hidden="true" />
        <p>{messages.app.backupOpening}</p>
      </div>
    );
  }
  return (
    <div className="status-panel error-state">
      <CircleAlert aria-hidden="true" size={28} />
      <h1>{messages.app.backupOpenFailed}</h1>
      <p>{messages.app.backupOpenFailedDetail}</p>
      <button className="primary-button" type="button" onClick={onRetry}>
        {messages.common.retry}
      </button>
    </div>
  );
}

function LoadingState() {
  const { messages } = useI18n();
  return (
    <div className="status-panel">
      <span className="spinner" aria-hidden="true" />
      <p>{messages.app.appOpening}</p>
    </div>
  );
}

function ErrorState({ code, onRetry }: { code: string; onRetry(): void }) {
  const { messages } = useI18n();
  return (
    <div className="status-panel error-state">
      <CircleAlert aria-hidden="true" size={28} />
      <h1>{messages.app.appOpenFailed}</h1>
      <p>
        {code === "store_unavailable"
          ? messages.app.localDataUnavailable
          : messages.app.backendUnavailable}
      </p>
      <p className="diagnostic-code">
        {messages.app.diagnosticCode(code)}
      </p>
      <HubButton type="button" onClick={onRetry}>
        {messages.common.retry}
      </HubButton>
    </div>
  );
}

function ReadyState({
  snapshot,
  onboardingStage,
  onRefresh,
  onCreated,
  onImported,
  onSelectImport,
  onReturnToEntry,
}: {
  snapshot: AppSnapshot;
  onboardingStage: OnboardingStage;
  onRefresh(): Promise<void>;
  onCreated(response: AccountBackupResponse): void;
  onImported(snapshot: AppSnapshot): void;
  onSelectImport(): void;
  onReturnToEntry(): void;
}) {
  const { messages } = useI18n();
  const { account } = snapshot;
  const networkState = snapshot.backend.network.state;

  return (
    <SolidSurface className="workspace">
      {(account.state !== "recovery_required" ||
        snapshot.backend.prereleaseDataArchived ||
        snapshot.backend.contentStorageDegraded) && (
        <div className="health-row">
          {account.state !== "recovery_required" && (
            <ConnectionStatus
              accountReady={account.state === "ready"}
              networkState={networkState}
              pairing={
                account.state === "uninitialized" ? account.pairing : null
              }
            />
          )}
          {snapshot.backend.prereleaseDataArchived && (
            <span className="health-warning" role="status">
              <CircleAlert aria-hidden="true" size={15} />
              {messages.app.prereleaseDataArchived}
            </span>
          )}
          {snapshot.backend.contentStorageDegraded && (
            <span className="health-warning" role="status">
              <CircleAlert aria-hidden="true" size={15} />
              {messages.app.contentStorageDegraded}
            </span>
          )}
        </div>
      )}

      {isUninitializedOnboardingStage(onboardingStage) && (
        <Onboarding
          stage={onboardingStage}
          onCreated={onCreated}
          onImported={onImported}
          onSelectImport={onSelectImport}
          onReturnToEntry={onReturnToEntry}
        />
      )}

      {onboardingStage.kind === "account_recovery" && (
        <AccountRecoveryGate
          account={onboardingStage.account}
          onRefresh={onRefresh}
        />
      )}
    </SolidSurface>
  );
}

function ConnectionStatus({
  accountReady,
  networkState,
  pairing,
}: {
  accountReady: boolean;
  networkState: AppSnapshot["backend"]["network"]["state"];
  pairing: JoinerPairingSnapshot | null;
}) {
  const { messages } = useI18n();
  if (pairing !== null) {
    if (pairing.state === "failed") {
      return (
        <HubStatus
          variant="danger"
          icon={<CircleAlert aria-hidden="true" size={16} />}
        >
          {messages.app.pairingFailed}
        </HubStatus>
      );
    }
    if (pairing.state === "recovery") {
      return (
        <span className="health-pending">
          <CircleAlert aria-hidden="true" size={16} />
          {messages.app.syncWaiting}
        </span>
      );
    }
    return (
      <span className="health-pending">
        <span className="spinner" aria-hidden="true" />
        {messages.app.pairing}
      </span>
    );
  }
  if (!accountReady) {
    return (
      <HubStatus variant="info">
        {messages.app.accountNotConfigured}
      </HubStatus>
    );
  }
  const descriptor = coarseNetworkState(networkState);
  return (
    <HubStatus
      variant={
        descriptor.tone === "running"
          ? "success"
          : descriptor.tone === "pending"
            ? "pending"
            : "offline"
      }
      icon={
        descriptor.tone === "unavailable" ? (
          <CircleAlert aria-hidden="true" size={16} />
        ) : undefined
      }
    >
      {messages.app[descriptor.title]}
    </HubStatus>
  );
}
