import { useEffect, useState } from "react";
import type { ActivityItemSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { formatDateTime } from "../../i18n/format";
import { HubDisclosure } from "../../shared/ui/primitive/HubDisclosure";
import { ActivityRow } from "./ActivityItems";

/** Bounded current-page group. Its rows retain independent details and cancellation targets. */
export function ActivityWaitingGroup({ items, peerName, morePages, selectedDeliveryId, onSelect }: {
  items: readonly ActivityItemSnapshot[]; peerName: string; morePages: boolean;
  selectedDeliveryId: string | null; onSelect(item: ActivityItemSnapshot): void;
}) {
  const { messages, localeTag } = useI18n();
  const [open, setOpen] = useState(false);
  useEffect(() => {
    if (items.some((item) => item.deliveryId === selectedDeliveryId)) setOpen(true);
  }, [selectedDeliveryId]);
  const attempted = items.flatMap((item) => item.localDelivery?.lastAttemptAtMs == null ? [] :
    Number.isFinite(item.localDelivery.lastAttemptAtMs) ? [item.localDelivery.lastAttemptAtMs] : []);
  const lastAttempt = attempted.length === 0 ? null : Math.max(...attempted);
  return <HubDisclosure className="activity-waiting-group" open={open} onOpenChange={setOpen} heavy
    trigger={<span className="activity-waiting-summary">
      <strong>{messages.activity.waitingGroup(items.length, peerName, morePages)}</strong>
      <span data-type="caption">{messages.activity.lastAttempt}: {formatDateTime(lastAttempt, localeTag)}</span>
    </span>}>
    <p className="activity-waiting-scope" data-type="caption">{messages.activity.waitingGroupScope}</p>
    <ol className="activity-list">
      {items.map((item) => <li key={item.deliveryId}>
        <button type="button" className="activity-row-trigger" aria-label={messages.activity.openDetails(peerName)}
          onClick={() => onSelect(item)}>
          <ActivityRow item={item} peerName={peerName} selected={item.deliveryId === selectedDeliveryId} />
        </button>
      </li>)}
    </ol>
  </HubDisclosure>;
}
