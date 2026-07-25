import { RefreshCw } from "lucide-react";
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { RouterProvider } from "react-router/dom";

import type { AppSnapshot } from "../../bridge/backend";
import { FinalizationStatus } from "../../features/onboarding/FinalizationStatus";
import { OnboardingRoute } from "../../features/onboarding/OnboardingRoute";
import {
  OnboardingHandoff,
  shouldSkipOnboardingHandoff,
} from "../../features/onboarding/visual/OnboardingHandoff";
import {
  IdentityGlass,
  OnboardingStage,
} from "../../features/onboarding/visual/OnboardingStage";
import {
  deriveOnboardingStage,
  isUninitializedOnboardingStage,
} from "../../features/onboarding/model/deriveStage";
import { useI18n } from "../../i18n/I18nProvider";
import type { LoadState } from "../../state/canonical/canonicalStore";
import { AppContent } from "../AppStates";
import { useSnapshotCoordinator } from "../bootstrap/SnapshotOwner";
import { activateProductAccount, productRouter } from "../router/router";

interface ShellGateProps {
  state: LoadState;
  onSnapshot(snapshot: AppSnapshot): boolean;
}

export function ShellGate({
  state,
  onSnapshot,
}: ShellGateProps) {
  const coordinator = useSnapshotCoordinator();
  const [createProfileSessionActive, setCreateProfileSessionActive] =
    useState(false);
  const onboardingJourneyActive = useRef(false);
  const stage = deriveOnboardingStage(state, {
    entrySubstep: "entry",
    backupSessionAccountId: null,
  });
  const settleOnboardingJourney = useCallback(() => {
    onboardingJourneyActive.current = false;
  }, []);

  useEffect(() => {
    if (
      state.kind === "ready" &&
      (isUninitializedOnboardingStage(stage) ||
        stage.kind === "backup_resume" ||
        stage.kind === "backup_reveal" ||
        createProfileSessionActive)
    ) {
      onboardingJourneyActive.current = true;
    }
  }, [createProfileSessionActive, stage, state.kind]);

  if (
    state.kind === "ready" &&
    (isUninitializedOnboardingStage(stage) ||
      stage.kind === "backup_resume" ||
      (stage.kind === "product" && createProfileSessionActive))
  ) {
    const identityRole =
      stage.kind === "product" ? "profile" : stage.kind;
    return (
      <GateFrame refreshDisabled identityRole={identityRole}>
        <OnboardingRoute
          state={state}
          onSnapshot={onSnapshot}
          onProfileSessionActiveChange={setCreateProfileSessionActive}
        />
      </GateFrame>
    );
  }

  if (stage.kind === "product" && state.kind === "ready") {
    return (
      <ProductRouterGate
        key={stage.accountId}
        accountId={stage.accountId}
        snapshot={state.snapshot}
        playHandoff={onboardingJourneyActive.current}
        onJourneySettled={settleOnboardingJourney}
      />
    );
  }

  return (
    <GateFrame
      refreshDisabled={state.kind !== "ready"}
      identityRole={stage.kind}
    >
      <AppContent
        state={state}
        onboardingStage={stage}
        onRetry={() => void coordinator.retryStartup()}
        onRefresh={() => coordinator.refresh()}
      />
    </GateFrame>
  );
}

function ProductRouterGate({
  accountId,
  snapshot,
  playHandoff,
  onJourneySettled,
}: {
  accountId: string;
  snapshot: AppSnapshot;
  playHandoff: boolean;
  onJourneySettled(): void;
}) {
  const { messages } = useI18n();
  const [activeAccountId, setActiveAccountId] = useState<string | null>(null);
  const skipHandoff = shouldSkipOnboardingHandoff();
  const [handoffComplete, setHandoffComplete] = useState(
    () => !playHandoff || skipHandoff,
  );
  const [finalizationConfirmed, setFinalizationConfirmed] = useState(
    () => !playHandoff || skipHandoff,
  );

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

  const completeHandoff = useCallback(() => {
    setHandoffComplete(true);
    onJourneySettled();
    window.setTimeout(() => {
      document
        .querySelector<HTMLElement>("[data-route-focus-fallback]")
        ?.focus({ preventScroll: true });
    }, 0);
  }, [onJourneySettled]);

  if (playHandoff && !finalizationConfirmed) {
    return (
      <GateFrame refreshDisabled identityRole="finalization">
        <FinalizationStatus
          snapshot={snapshot}
          onContinue={() => setFinalizationConfirmed(true)}
          continueDisabled={activeAccountId !== accountId}
        />
      </GateFrame>
    );
  }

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

  return (
    <>
      <RouterProvider router={productRouter} />
      {!handoffComplete && (
        <OnboardingHandoff onComplete={completeHandoff} />
      )}
    </>
  );
}

function GateFrame({
  children,
  refreshDisabled = false,
  identityRole,
}: {
  children: ReactNode;
  refreshDisabled?: boolean;
  identityRole: string;
}) {
  const { messages } = useI18n();
  const coordinator = useSnapshotCoordinator();
  return (
    <OnboardingStage role={identityRole}>
      <main className="shell onboarding-shell-frame">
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
          <IdentityGlass role={identityRole}>{children}</IdentityGlass>
        </section>
      </main>
    </OnboardingStage>
  );
}
