import { RefreshCw } from "lucide-react";
import { AlertIcon } from "../../shared/ui/icons/HubIcons";
import { useEffect, useRef, useState } from "react";

import type { AccountSnapshot } from "../../bridge/backend";
import { safeDiagnosticCode } from "../feedback/feedbackModel";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { feedbackStore } from "../../state/utility/feedbackStore";
import { utilityStore } from "../../state/utility/utilityStore";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { createTargetRequestCoordinator } from "../feedback/targetRequestCoordinator";

type RecoveryAccount = Extract<
  AccountSnapshot,
  { state: "recovery_required" }
>;

export function AccountRecoveryGate({
  account,
  onRefresh,
}: {
  account: RecoveryAccount;
  onRefresh(): Promise<void>;
}) {
  const { messages } = useI18n();
  const refreshState = useCanonicalStore((state) => state.refreshState);
  const requests = useRef(createTargetRequestCoordinator());
  const [refreshing, setRefreshing] = useState(false);
  const target = {
    targetId: account.accountId ?? "unbound-account",
    generation: account.deviceGeneration ?? 0,
  };

  useEffect(() => {
    utilityStore.getState().reset();
    feedbackStore.getState().reset();
    requests.current.activate(target);
    return () => requests.current.activate(null);
  }, [account.accountId, account.deviceGeneration]);

  async function refresh() {
    setRefreshing(true);
    try {
      await requests.current.run(target, onRefresh, () => {});
      setRefreshing(requests.current.isInFlight(target));
    } catch {
      setRefreshing(false);
    }
  }

  return (
    <section
      className="status-panel error-state recovery-gate"
      aria-labelledby="account-recovery-title"
      role="alert"
      aria-live="assertive"
    >
      <AlertIcon aria-hidden="true" size={30} />
      <h1 id="account-recovery-title">
        {messages.recovery.accountRequired}
      </h1>
      <p>{messages.recovery.accountDetail}</p>
      <p>{messages.recovery.normalActionsBlocked}</p>
      {refreshState.kind === "error" && (
        <div className="form-error" role="alert">
          <p>{messages.recovery.refreshFailed}</p>
          <code>
            {messages.feedback.diagnosticCode(
              safeDiagnosticCode(refreshState.code),
            )}
          </code>
        </div>
      )}
      <HubButton
        type="button"
        onClick={() => void refresh()}
        busy={refreshing}
        disabled={refreshing}
      >
        <RefreshCw aria-hidden="true" size={17} />
        {messages.recovery.refresh}
      </HubButton>
    </section>
  );
}
