import {
  CircleUserRound,
  Database,
  Laptop,
  Network,
} from "lucide-react";
import type { ReactNode } from "react";

import type { AppSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { deriveFinalizationStatus } from "./model/finalizationStatus";

export function FinalizationStatus({
  snapshot,
  onContinue,
  continueDisabled = false,
}: {
  snapshot: AppSnapshot;
  onContinue?(): void;
  continueDisabled?: boolean;
}) {
  const { messages } = useI18n();
  const status = deriveFinalizationStatus(snapshot);
  if (status === null) return null;

  const deviceReady = status.device === "secured";
  const storageReady = status.storage === "ready";
  const networkReady = status.network === "ready";

  return (
    <section
      className="finalization-status"
      aria-live="polite"
      aria-labelledby="finalization-title"
    >
      <header>
        <h1 id="finalization-title">
          {messages.onboarding.finalizationTitle}
        </h1>
        <p>{messages.onboarding.finalizationDetail}</p>
      </header>
      <ul className="finalization-status-list">
        <FinalizationRow
          icon={<CircleUserRound aria-hidden="true" size={20} />}
          label={messages.onboarding.finalizationIdentity}
          detail={messages.onboarding.finalizationIdentityReady}
          tone="ready"
        />
        <FinalizationRow
          icon={<Laptop aria-hidden="true" size={20} />}
          label={messages.onboarding.finalizationDevice}
          detail={
            deviceReady
              ? messages.onboarding.finalizationDeviceSecured
              : messages.onboarding.finalizationDeviceAttention
          }
          tone={deviceReady ? "ready" : "attention"}
        />
        <FinalizationRow
          icon={<Database aria-hidden="true" size={20} />}
          label={messages.onboarding.finalizationStorage}
          detail={storageLabel(status.storage, messages.onboarding)}
          tone={storageReady ? "ready" : "attention"}
        />
        <FinalizationRow
          icon={<Network aria-hidden="true" size={20} />}
          label={messages.onboarding.finalizationNetwork}
          detail={networkLabel(status.network, messages.onboarding)}
          tone={networkReady ? "ready" : "neutral"}
        />
      </ul>
      {!networkReady && (
        <p className="finalization-network-note">
          {messages.onboarding.finalizationNetworkNonBlocking}
        </p>
      )}
      {onContinue !== undefined && (
        <button
          className="primary-button finalization-continue"
          type="button"
          onClick={onContinue}
          disabled={continueDisabled}
        >
          {continueDisabled
            ? messages.onboarding.finalizationPreparing
            : messages.onboarding.finalizationContinue}
        </button>
      )}
    </section>
  );
}

function FinalizationRow({
  icon,
  label,
  detail,
  tone,
}: {
  icon: ReactNode;
  label: string;
  detail: string;
  tone: "ready" | "neutral" | "attention";
}) {
  return (
    <li data-tone={tone}>
      <span className="finalization-status-icon">{icon}</span>
      <span>
        <strong>{label}</strong>
        <small>{detail}</small>
      </span>
    </li>
  );
}

type OnboardingCatalog = ReturnType<typeof useI18n>["messages"]["onboarding"];

function storageLabel(
  storage: "ready" | "degraded" | "unavailable",
  messages: OnboardingCatalog,
): string {
  switch (storage) {
    case "ready":
      return messages.finalizationStorageReady;
    case "degraded":
      return messages.finalizationStorageDegraded;
    case "unavailable":
      return messages.finalizationStorageUnavailable;
  }
}

function networkLabel(
  network: AppSnapshot["backend"]["network"]["state"],
  messages: OnboardingCatalog,
): string {
  switch (network) {
    case "unconfigured":
      return messages.finalizationNetworkUnconfigured;
    case "waiting_for_account":
      return messages.finalizationNetworkWaiting;
    case "starting":
      return messages.finalizationNetworkStarting;
    case "ready":
      return messages.finalizationNetworkReady;
    case "error":
      return messages.finalizationNetworkError;
    case "stopped":
      return messages.finalizationNetworkStopped;
  }
}
