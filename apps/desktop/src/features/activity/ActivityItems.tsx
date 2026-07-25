import {
  ArrowDownLeft,
  ArrowUpRight,
  Ban,
  CircleHelp,
  CircleX,
  Clock3,
  EyeOff,
  HardDriveUpload,
  RefreshCw,
  TimerOff,
  Trash2,
} from "lucide-react";
import { BusyIcon, SuccessIcon } from "../../shared/ui/icons/HubIcons";

import type {
  ActivityItemSnapshot,
  ContentProviderActivitySnapshot,
} from "../../bridge/backend";
import { formatBytes, formatDateTime } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";

export function ProviderActivityItem({
  item,
}: {
  item: ContentProviderActivitySnapshot;
}) {
  const { localeTag, messages } = useI18n();
  return (
    <li className={`provider-activity-item provider-outcome-${item.outcome}`}>
      <span className="activity-direction" title={messages.activity.outgoingContent}>
        <HardDriveUpload aria-hidden="true" size={17} />
      </span>
      <span className="activity-summary-copy">
        <strong>
          {item.authorizedPeerAccountId ??
            item.endpointIdPrefix ??
            messages.common.unknownPeer}
        </strong>
        <span>
          {messages.activity.providerOutcome(item.outcome)} ·{" "}
          {item.contentIdPrefix ?? item.ciphertextHashPrefix} ·{" "}
          {formatBytes(item.byteCount, localeTag, messages.common.units)}
        </span>
      </span>
      <time dateTime={new Date(item.occurredAtMs).toISOString()}>
        {formatDateTime(item.occurredAtMs, localeTag)}
      </time>
    </li>
  );
}

export function ActivityItem({
  item,
  peerName,
  actionPending,
  actionsDisabled,
  actionResult,
  onRetry,
  onCancel,
}: {
  item: ActivityItemSnapshot;
  peerName: string;
  actionPending: boolean;
  actionsDisabled: boolean;
  actionResult: {
    tone: "pending" | "success" | "warning" | "error";
    message: string;
  } | null;
  onRetry(): void;
  onCancel(): void;
}) {
  const { localeTag, messages } = useI18n();
  const actionable =
    item.direction === "outgoing" && (item.state === "pending" || item.state === "retrying");

  return (
    <li className={`activity-item activity-state-${item.state}`}>
      <details>
        <summary>
          <span
            className="activity-direction"
            title={messages.activity.direction(item.direction)}
          >
            {item.direction === "incoming" ? (
              <ArrowDownLeft aria-hidden="true" size={17} />
            ) : (
              <ArrowUpRight aria-hidden="true" size={17} />
            )}
          </span>
          <span className="activity-summary-copy">
            <strong>{peerName}</strong>
            <span>
              {messages.activity.packetKind(item.packetKind)} · {item.contentType} ·{" "}
              {formatBytes(item.byteCount, localeTag, messages.common.units)}
            </span>
          </span>
          <span className="activity-summary-state">
            <StateIcon state={item.state} />
            <span>{messages.activity.state(item.state)}</span>
          </span>
          <time dateTime={new Date(item.createdAtMs).toISOString()}>
            {formatDateTime(item.createdAtMs, localeTag)}
          </time>
        </summary>

        <dl className="activity-metadata">
          <div>
            <dt>{messages.activity.packetId}</dt>
            <dd>{item.packetId}</dd>
          </div>
          <div>
            <dt>{messages.activity.deliveryId}</dt>
            <dd>{item.deliveryId}</dd>
          </div>
          <div>
            <dt>{messages.activity.localRecordDevice}</dt>
            <dd>
              {item.localDeviceId} ·{" "}
              {messages.common.generation(item.localDeviceGeneration)}
            </dd>
          </div>
          <div>
            <dt>{messages.activity.attempt}</dt>
            <dd>{item.localDelivery?.attemptCount ?? "-"}</dd>
          </div>
          <div>
            <dt>{messages.activity.lastAttempt}</dt>
            <dd>
              {formatDateTime(item.localDelivery?.lastAttemptAtMs ?? null, localeTag)}
            </dd>
          </div>
          <div>
            <dt>{messages.activity.nextAttempt}</dt>
            <dd>
              {formatDateTime(item.localDelivery?.nextRetryAtMs ?? null, localeTag)}
            </dd>
          </div>
        </dl>
        {actionResult !== null && (
          <p
            className={`activity-action-result activity-action-${actionResult.tone}`}
            role={actionResult.tone === "error" || actionResult.tone === "warning" ? "alert" : "status"}
          >
            {actionResult.message}
          </p>
        )}
        {actionable && (
          <div className="activity-actions">
            <button type="button" onClick={onRetry} disabled={actionsDisabled}>
              {actionPending ? (
                <BusyIcon className="button-spinner" aria-hidden="true" size={15} />
              ) : (
                <RefreshCw aria-hidden="true" size={15} />
              )}
              {messages.activity.retry}
            </button>
            <button
              type="button"
              className="danger-action"
              onClick={onCancel}
              disabled={actionsDisabled}
            >
              <Trash2 aria-hidden="true" size={15} />
              {messages.activity.cancelDelivery}
            </button>
          </div>
        )}
      </details>
    </li>
  );
}

function StateIcon({ state }: { state: ActivityItemSnapshot["state"] }) {
  switch (state) {
    case "sent":
    case "received":
      return <SuccessIcon aria-hidden="true" size={16} />;
    case "pending":
      return <Clock3 aria-hidden="true" size={16} />;
    case "retrying":
      return <RefreshCw aria-hidden="true" size={16} />;
    case "failed":
      return <CircleX aria-hidden="true" size={16} />;
    case "expired":
      return <TimerOff aria-hidden="true" size={16} />;
    case "unavailable":
      return <CircleHelp aria-hidden="true" size={16} />;
    case "ignored":
      return <EyeOff aria-hidden="true" size={16} />;
    case "blocked":
      return <Ban aria-hidden="true" size={16} />;
  }
}
