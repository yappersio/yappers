import { AlertIcon } from "../shared/ui/icons/HubIcons";

import type {
  AppSnapshot,
  JoinerPairingSnapshot,
} from "../bridge/backend";
import type { OnboardingStage } from "../features/onboarding/model/deriveStage";
import { AccountRecoveryGate } from "../features/recovery/AccountRecoveryGate";
import { useI18n } from "../i18n/I18nProvider";
import { SolidSurface } from "../shared/ui/material/Surfaces";
import { HubButton } from "../shared/ui/primitive/HubButton";
import { HubStatus } from "../shared/ui/primitive/HubStatus";
import type { LoadState } from "../state/canonical/canonicalStore";
import { coarseNetworkState } from "./shell/GlobalStatusEdge";
import { safeDiagnosticCode } from "../features/feedback/feedbackModel";

export function AppContent({
  state,
  onboardingStage,
  onRetry,
  onRefresh,
}: {
  state: LoadState;
  onboardingStage: OnboardingStage;
  onRetry(): void;
  onRefresh(): Promise<void>;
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
    />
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
  const diagnosticCode = safeDiagnosticCode(code);
  return (
    <div className="status-panel error-state">
      <AlertIcon aria-hidden="true" size={28} />
      <h1>{messages.app.appOpenFailed}</h1>
      <p>
        {code === "store_unavailable"
          ? messages.app.localDataUnavailable
          : messages.app.backendUnavailable}
      </p>
      <p className="diagnostic-code">
        {messages.app.diagnosticCode(diagnosticCode)}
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
}: {
  snapshot: AppSnapshot;
  onboardingStage: OnboardingStage;
  onRefresh(): Promise<void>;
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
              <AlertIcon aria-hidden="true" size={15} />
              {messages.app.prereleaseDataArchived}
            </span>
          )}
          {snapshot.backend.contentStorageDegraded && (
            <span className="health-warning" role="status">
              <AlertIcon aria-hidden="true" size={15} />
              {messages.app.contentStorageDegraded}
            </span>
          )}
        </div>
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
          icon={<AlertIcon aria-hidden="true" size={16} />}
        >
          {messages.app.pairingFailed}
        </HubStatus>
      );
    }
    if (pairing.state === "recovery") {
      return (
        <span className="health-pending">
          <AlertIcon aria-hidden="true" size={16} />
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
          <AlertIcon aria-hidden="true" size={16} />
        ) : undefined
      }
    >
      {messages.app[descriptor.title]}
    </HubStatus>
  );
}
