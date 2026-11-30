// Finalization (design-system 10.13.7): the Ready step. Four status rows
// (identity, this device, local storage, network) from the account's
// current state, the note that the network never holds this step, and
// Enter Hub, disabled with its reason while the product router activates
// the account. The press keeps the button's rectangle as the handoff's
// origin; the handoff host renders this card again as its `ghost` under the
// cover.

import { CircleUserRound, Database, Laptop, Network } from "lucide-react";
import { useId, type ReactNode } from "react";

import type { AppSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubStatus, type HubStatusVariant } from "../../shared/ui/primitive/HubStatus";
import { MailboxSignupNotice } from "../mailbox/MailboxSignupNotice";
import { useMailboxSignup } from "../mailbox/useMailboxSignup";
import { deriveFinalizationStatus } from "./model/finalizationStatus";
import { OnboardingCard } from "./OnboardingCard";

type OnboardingCatalog = ReturnType<typeof useI18n>["messages"]["onboarding"];
type NetworkState = AppSnapshot["backend"]["network"]["state"];

let handoffOrigin: DOMRect | null = null;

/** The Enter Hub button's rectangle at the press (the handoff's `c0`), once. */
export function takeHandoffOrigin(): DOMRect | null {
  const rect = handoffOrigin;
  handoffOrigin = null;
  return rect;
}

export function FinalizationStatus({
  snapshot,
  onContinue,
  continueDisabled = false,
  ghost = false,
}: {
  snapshot: AppSnapshot;
  onContinue?(): void;
  continueDisabled?: boolean;
  ghost?: boolean;
}) {
  const { messages } = useI18n();
  const copy = messages.onboarding;
  const reasonId = useId();
  const mailboxSignup = useMailboxSignup();
  const status = deriveFinalizationStatus(snapshot);
  if (status === null) return null;

  const network = networkRow(status.network, copy);
  return (
    <OnboardingCard
      step="ready"
      title={copy.finalizationTitle}
      lead={<p>{copy.finalizationDetail}</p>}
      status={!ghost}
      ghost={ghost}
      feedback={
        status.network !== "ready" || continueDisabled ? (
          <>
            {status.network !== "ready" ? (
              <p data-scope="onboarding" data-part="note" data-type="caption"
                className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-note"
              >
                {copy.finalizationNetworkNonBlocking}
              </p>
            ) : null}
            {continueDisabled ? (
              <p id={reasonId} data-scope="onboarding" data-part="note" data-type="caption"
                className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-note"
              >
                {copy.finalizationPreparing}
              </p>
            ) : null}
          </>
        ) : undefined
      }
      feedbackLines={2}
      actions={
        onContinue !== undefined || ghost ? (
          <HubButton
            variant="primary"
            size="lg"
            disabled={continueDisabled}
            aria-describedby={continueDisabled ? reasonId : undefined}
            onClick={(event) => {
              handoffOrigin = event.currentTarget.getBoundingClientRect();
              onContinue?.();
            }}
          >
            {copy.finalizationContinue}
          </HubButton>
        ) : undefined
      }
    >
      <ul data-scope="onboarding" data-part="status-list"
        className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-status-list"
      >
        <StatusRow
          icon={<CircleUserRound aria-hidden="true" size={20} />}
          label={copy.finalizationIdentity}
          variant="success"
          detail={copy.finalizationIdentityReady}
        />
        <StatusRow
          icon={<Laptop aria-hidden="true" size={20} />}
          label={copy.finalizationDevice}
          variant={status.device === "secured" ? "success" : "warning"}
          detail={
            status.device === "secured"
              ? copy.finalizationDeviceSecured
              : copy.finalizationDeviceAttention
          }
        />
        <StatusRow
          icon={<Database aria-hidden="true" size={20} />}
          label={copy.finalizationStorage}
          variant={
            status.storage === "ready"
              ? "success"
              : status.storage === "degraded"
                ? "warning"
                : "danger"
          }
          detail={
            status.storage === "ready"
              ? copy.finalizationStorageReady
              : status.storage === "degraded"
                ? copy.finalizationStorageDegraded
                : copy.finalizationStorageUnavailable
          }
        />
        <StatusRow
          icon={<Network aria-hidden="true" size={20} />}
          label={copy.finalizationNetwork}
          variant={network.variant}
          detail={network.detail}
        />
      </ul>
      {mailboxSignup !== null && (
        <MailboxSignupNotice status={mailboxSignup} className="onboarding-mailbox-signup" />
      )}
    </OnboardingCard>
  );
}

function StatusRow({
  icon,
  label,
  variant,
  detail,
}: {
  icon: ReactNode;
  label: string;
  variant: HubStatusVariant;
  detail: string;
}) {
  return (
    <li data-scope="onboarding" data-part="status-row"
      className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-status-row"
    >
      <span data-scope="onboarding" data-part="status-icon"
        className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-status-icon"
      >
        {icon}
      </span>
      <span data-scope="onboarding" data-part="status-label" data-type="author"
        className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-status-label"
      >
        {label}
      </span>
      <HubStatus variant={variant}>{detail}</HubStatus>
    </li>
  );
}

function networkRow(
  network: NetworkState,
  copy: OnboardingCatalog,
): { variant: HubStatusVariant; detail: string } {
  switch (network) {
    case "unconfigured":
      return { variant: "info", detail: copy.finalizationNetworkUnconfigured };
    case "waiting_for_account":
      return { variant: "pending", detail: copy.finalizationNetworkWaiting };
    case "starting":
      return { variant: "pending", detail: copy.finalizationNetworkStarting };
    case "ready":
      return { variant: "success", detail: copy.finalizationNetworkReady };
    case "error":
      return { variant: "danger", detail: copy.finalizationNetworkError };
    case "stopped":
      return { variant: "offline", detail: copy.finalizationNetworkStopped };
  }
}
