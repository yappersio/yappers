// The startup states in the pre-product frame (design-system 10.14):
// loading (the look's stage with the wordmark and a spinner, no card, shown
// only after 300 ms so a fast start never flashes it), the startup error
// card (a title per code, the explanation, the diagnostic code and Retry,
// which a schema reset never offers), and the account recovery gate with
// the health row above it.

import { useEffect, useState } from "react";

import { safeDiagnosticCode } from "../features/feedback/feedbackModel";
import type { OnboardingStage } from "../features/onboarding/model/deriveStage";
import { OnboardingCard } from "../features/onboarding/OnboardingCard";
import { AccountRecoveryGate } from "../features/recovery/AccountRecoveryGate";
import { useI18n } from "../i18n/I18nProvider";
import { useDecor } from "../shared/theme/decorSlots";
import { AlertIcon } from "../shared/ui/icons/HubIcons";
import { HubButton } from "../shared/ui/primitive/HubButton";
import { HubSpinner } from "../shared/ui/primitive/HubSpinner";
import { HubStatus } from "../shared/ui/primitive/HubStatus";
import { useCanonicalStore, type LoadState } from "../state/canonical/canonicalStore";

/** The loading state waits this long before it shows (design-system 10.14). */
const LOADING_SHOW_DELAY_MS = 300;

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
    return <ErrorState key={state.code} code={state.code} onRetry={onRetry} />;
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
  const Wordmark = useDecor("Wordmark");
  const [shown, setShown] = useState(false);
  useEffect(() => {
    const timer = window.setTimeout(() => setShown(true), LOADING_SHOW_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, []);
  return (
    <div
      data-scope="startup"
      data-part="loading"
      data-shown={shown ? "" : undefined}
      role="status"
      aria-busy="true"
      className="hub-has-scope hub-scope-startup hub-has-part hub-part-loading"
    >
      {shown ? (
        <>
          <Wordmark size="lg" />
          <span data-scope="startup" data-part="loading-line" data-type="body"
            className="hub-has-scope hub-scope-startup hub-has-part hub-part-loading-line"
          >
            <HubSpinner size={20} />
            {messages.app.appOpening}
          </span>
        </>
      ) : null}
    </div>
  );
}

function ErrorState({ code, onRetry }: { code: string; onRetry(): void }) {
  const { messages } = useI18n();
  const [retrying, setRetrying] = useState(false);
  // Any new startup answer (the same failure again included) ends the busy state.
  const load = useCanonicalStore((state) => state.loadState);
  useEffect(() => setRetrying(false), [load]);
  const diagnosticCode = safeDiagnosticCode(code);
  const schema = code === "store_schema_reset_required";
  const title = schema
    ? messages.recovery.startupSchemaTitle
    : code === "store_unavailable"
      ? messages.recovery.startupStoreTitle
      : messages.recovery.startupBackendTitle;
  const detail = schema
    ? messages.app.schemaResetRequired
    : code === "store_unavailable"
      ? messages.app.localDataUnavailable
      : messages.app.backendUnavailable;
  return (
    <OnboardingCard
      title={title}
      lead={<p>{detail}</p>}
      feedback={
        <p data-scope="onboarding" data-part="code" data-type="micro"
          className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-code"
        >
          {messages.app.diagnosticCode(diagnosticCode)}
        </p>
      }
      actions={
        schema ? undefined : (
          <HubButton
            variant="primary"
            size="lg"
            busy={retrying}
            onClick={() => {
              setRetrying(true);
              onRetry();
            }}
          >
            {messages.common.retry}
          </HubButton>
        )
      }
    >
      <span data-scope="startup" data-part="error-mark" aria-hidden="true"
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
