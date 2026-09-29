import { ArrowDownLeft, ArrowUpRight, Trash2, RefreshCw } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import {
  cancelDelivery,
  commandErrorCode,
  retryDelivery,
  type ActivityItemSnapshot,
  type DeliveryActionResponse,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { formatBytes, formatDateTime } from "../../i18n/format";
import { userTextLang } from "../../shared/theme/userTextLang";
import { SheetPanel } from "../../shared/ui/overlay/HubSheet";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../shared/ui/primitive/HubButton";

type ActionTone = "pending" | "success" | "warning" | "error";

/**
 * The selected stream item's details (design-system 10.16, C): the metadata
 * list, the action result line, Retry delivery and Cancel delivery (through
 * the confirmation service, neutral tone). Content for `ContextSlot`, on the
 * sheet's panel inset.
 */
export function ActivityDetails({
  item,
  peerName,
  onChanged,
}: {
  item: ActivityItemSnapshot;
  peerName: string;
  onChanged(): void;
}) {
  const { localeTag, messages } = useI18n();
  const confirm = useConfirm();
  const [pending, setPending] = useState(false);
  const [result, setResult] = useState<{ tone: ActionTone; message: string } | null>(null);
  const generation = useRef(0);

  useEffect(() => {
    generation.current += 1;
    setPending(false);
    setResult(null);
  }, [item.deliveryId, item.deliveryRevision]);

  const actionable =
    item.direction === "outgoing" && (item.state === "pending" || item.state === "retrying");

  async function retry() {
    if (pending) return;
    const generationId = ++generation.current;
    setPending(true);
    setResult({ tone: "pending", message: messages.activity.retryPending });
    try {
      const response = await retryDelivery(item.peerAccountId, item.deliveryId);
      if (generation.current !== generationId) return;
      setResult({
        tone: response.delivered > 0 ? "success" : "pending",
        message: messages.activity.retryResult(response.delivered, response.deferred),
      });
      onChanged();
    } catch (error) {
      if (generation.current !== generationId) return;
      setResult({ tone: "error", message: messages.activity.actionError(commandErrorCode(error)) });
    } finally {
      if (generation.current === generationId) setPending(false);
    }
  }

  async function cancel() {
    const generationId = generation.current;
    const confirmed = await confirm<DeliveryActionResponse>({
      title: messages.activity.confirmCancel,
      description: messages.activity.confirmCancelDescription(peerName),
      confirmLabel: messages.activity.cancelDelivery,
      cancelLabel: messages.activity.keep,
      tone: "neutral",
      action: async () => {
        try {
          return { ok: true, value: await cancelDelivery(item.peerAccountId, item.deliveryId) };
        } catch (error) {
          return { ok: false, message: messages.activity.actionError(commandErrorCode(error)) };
        }
      },
    });
    if (confirmed.status !== "confirmed" || confirmed.value === undefined) return;
    if (generation.current !== generationId) return;
    setResult({
      tone: confirmed.value.mailboxDelete === "failed" ? "warning" : "success",
      message: messages.activity.cancelResult(confirmed.value.state, confirmed.value.mailboxDelete),
    });
    onChanged();
  }

  return (
    <SheetPanel>
      {/* Who and what first, in words; the technical record under it (THEME2). */}
      <header className="activity-details-summary">
        <span className="activity-details-direction" aria-hidden="true">
          {item.direction === "incoming" ? <ArrowDownLeft size={18} /> : <ArrowUpRight size={18} />}
        </span>
        <span className="activity-details-copy">
          <strong data-type="panel-title" lang={userTextLang(peerName)}>
            {peerName}
          </strong>
          <span data-type="caption">
            {messages.activity.packetKind(item.packetKind)}
            {" \u00b7 "}
            {messages.activity.direction(item.direction)}
          </span>
          <span data-type="caption" data-state={item.state} className="activity-details-state">
            {messages.activity.state(item.state)}
            {" \u00b7 "}
            {formatDateTime(item.createdAtMs, localeTag)}
          </span>
        </span>
      </header>
      <h3 className="activity-details-heading" data-type="section-label">
        {messages.activity.technicalDetails}
      </h3>
      <dl className="activity-metadata">
        <MetaRow label={messages.activity.packetId} value={item.packetId} />
        <MetaRow label={messages.activity.deliveryId} value={item.deliveryId} />
        <MetaRow label={messages.activity.contentType} value={item.contentType} />
        <MetaRow
          label={messages.activity.size}
          value={formatBytes(item.byteCount, localeTag, messages.common.units)}
        />
        <MetaRow
          label={messages.activity.localRecordDevice}
          value={`${item.localDeviceId} \u00b7 ${messages.common.generation(item.localDeviceGeneration)}`}
        />
        <MetaRow label={messages.activity.attempt} value={String(item.localDelivery?.attemptCount ?? "-")} />
        <MetaRow
          label={messages.activity.lastAttempt}
          value={formatDateTime(item.localDelivery?.lastAttemptAtMs ?? null, localeTag)}
        />
        <MetaRow
          label={messages.activity.nextAttempt}
          value={formatDateTime(item.localDelivery?.nextRetryAtMs ?? null, localeTag)}
        />
        <MetaRow
          label={messages.activity.terminalTime}
          value={formatDateTime(item.localDelivery?.terminalAtMs ?? null, localeTag)}
        />
      </dl>

      {result !== null && (
        <p
          className={`activity-action-result activity-action-${result.tone}`}
          role={result.tone === "error" || result.tone === "warning" ? "alert" : "status"}
        >
          {result.message}
        </p>
      )}

      {actionable && (
        <div className="activity-details-actions">
          <HubButton
            type="button"
            busy={pending}
            disabled={pending}
            icon={<RefreshCw aria-hidden="true" size={15} />}
            onClick={() => void retry()}
          >
            {messages.activity.retry}
          </HubButton>
          <HubButton
            type="button"
            variant="danger"
            disabled={pending}
            icon={<Trash2 aria-hidden="true" size={15} />}
            onClick={() => void cancel()}
          >
            {messages.activity.cancelDelivery}
          </HubButton>
        </div>
      )}
    </SheetPanel>
  );
}

function MetaRow({ label, value }: { label: string; value: string }) {
  return (
    <div>
      <dt>{label}</dt>
      <dd>{value}</dd>
    </div>
  );
}
