// Account recovery (design-system 10.14): this device needs recovery. The
// card says what is blocked, shows a failed refresh with its diagnostic
// code, and offers Refresh (busy while it runs, one request per account
// generation). Entering the gate resets the utility and feedback stores, so
// nothing from the account's normal session lingers.

import { RefreshCw } from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";

import type { AccountSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { feedbackStore } from "../../state/utility/feedbackStore";
import { utilityStore } from "../../state/utility/utilityStore";
import { safeDiagnosticCode } from "../feedback/feedbackModel";
import { createTargetRequestCoordinator } from "../feedback/targetRequestCoordinator";
import { OnboardingCard } from "../onboarding/OnboardingCard";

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
  const { messages } = useI18n();
  const copy = messages.recovery;
  const restore = account.restoreStatus ?? null;
  const refreshState = useCanonicalStore((state) => state.refreshState);
  const requests = useRef(createTargetRequestCoordinator());
  const [refreshing, setRefreshing] = useState(false);
  const restoreKey = restore === null ? "" : JSON.stringify(restore.binding);
  const target = {
    targetId: restoreKey || account.accountId || "unbound-account",
    generation: account.deviceGeneration ?? 0,
  };

  useEffect(() => {
    utilityStore.getState().reset();
    feedbackStore.getState().reset();
    requests.current.activate(target);
    return () => requests.current.activate(null);
  }, [account.accountId, account.deviceGeneration, restoreKey]);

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
    <OnboardingCard
      title={restore === null ? copy.accountRequired : restore.phase === "incomplete" ? copy.restoreIncomplete : copy.restoreTitle}
      lead={restore === null ? <p>{copy.accountDetail}</p> : (
        <div role="status" aria-live="polite" aria-atomic="true">
          <p>{copy.restoreReason(restore.reason)}</p>
          <p>{restore.retrying ? copy.restoreRetrying : copy.restorePaused}</p>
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
        <HubButton
          variant="primary"
          size="lg"
          icon={<RefreshCw aria-hidden="true" size={18} />}
          busy={refreshing}
          onClick={() => void refresh()}
        >
          {copy.refresh}
        </HubButton>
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
    </OnboardingCard>
  );
}
