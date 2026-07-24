import { RefreshCw } from "lucide-react";
import { useEffect, useState, type ReactNode } from "react";
import { RouterProvider } from "react-router/dom";

import type { AppSnapshot } from "../../bridge/backend";
import { OnboardingRoute } from "../../features/onboarding/OnboardingRoute";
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
  const stage = deriveOnboardingStage(state, {
    entrySubstep: "entry",
    backupSessionAccountId: null,
  });

  if (
    state.kind === "ready" &&
    (isUninitializedOnboardingStage(stage) ||
      stage.kind === "backup_resume" ||
      (stage.kind === "product" && createProfileSessionActive))
  ) {
    return (
      <GateFrame refreshDisabled>
        <OnboardingRoute
          state={state}
          onSnapshot={onSnapshot}
          onProfileSessionActiveChange={setCreateProfileSessionActive}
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
