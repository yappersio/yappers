import { CircleHelp, History } from "lucide-react";
import { AlertIcon, BusyIcon, CloseIcon } from "../../shared/ui/icons/HubIcons";
import { useEffect, useMemo, useRef, useState } from "react";

import {
  cancelDelivery,
  commandErrorCode,
  retryDelivery,
  type ActivityItemSnapshot,
  type ContentProviderActivitySnapshot,
  type ContactSnapshot,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { InspectorFrame } from "../../shared/ui/utility/InspectorFrame";
import { ActivityItem, ProviderActivityItem } from "./ActivityItems";
import { activityQueryAdapter } from "./ActivityQueryAdapter";
import { useActivityStore } from "./activityStore";
import { mergeActivityChronology } from "./activityChronology";

const MAX_ACTIVITY_ITEMS = 50;

interface ActivityProps {
  revision: number;
  contacts: ContactSnapshot[];
  onClose(): void;
}

export function ActivitySidebar({
  revision,
  contacts,
  onClose,
  onViewAll,
  onHelp,
}: ActivityProps & { onViewAll(): void; onHelp(): void }) {
  const { messages } = useI18n();
  const recent = useActivityStore((state) => state.recent);

  useEffect(() => {
    void activityQueryAdapter.openRecent(revision);
    return () => activityQueryAdapter.closeRecent();
  }, []);

  useEffect(() => {
    void activityQueryAdapter.invalidateRecent(revision);
  }, [revision]);

  return (
    <InspectorFrame
      id="activity-sidebar"
      kind="network-activity"
      className="activity-sidebar"
      labelledBy="activity-sidebar-title"
      header={
        <header className="activity-sidebar-header">
          <div>
            <h2 id="activity-sidebar-title">{messages.activity.title}</h2>
            <span>{messages.activity.recentPackets(MAX_ACTIVITY_ITEMS)}</span>
          </div>
          <div className="activity-sidebar-header-actions">
            <button
              className="icon-button compact-icon-button"
              type="button"
              onClick={onHelp}
              aria-label={messages.activity.help}
              title={messages.activity.help}
              data-focus-origin="inspector-help-trigger"
            >
              <CircleHelp aria-hidden="true" size={18} />
            </button>
            <button
              className="icon-button compact-icon-button"
              type="button"
              onClick={onViewAll}
              aria-label={messages.activity.showAll}
              title={messages.activity.allActivity}
            >
              <History aria-hidden="true" size={18} />
            </button>
            <button
              className="icon-button compact-icon-button"
              type="button"
              onClick={onClose}
              aria-label={messages.activity.closeActivity}
              title={messages.common.close}
              autoFocus
            >
              <CloseIcon aria-hidden="true" size={18} />
            </button>
          </div>
        </header>
      }
    >
      <ActivityBody
        items={recent.items}
        providerItems={recent.providerItems}
        errorCode={recent.errorCode}
        contacts={contacts}
        onChanged={() => void activityQueryAdapter.retryRecent(revision)}
        onRetryLoad={() => void activityQueryAdapter.retryRecent(revision)}
      />
    </InspectorFrame>
  );
}

export function ActivityBody({
  items,
  providerItems,
  errorCode,
  contacts,
  onChanged,
  onRetryLoad,
}: {
  items: ActivityItemSnapshot[] | null;
  providerItems: ContentProviderActivitySnapshot[] | null;
  errorCode: string | null;
  contacts: ContactSnapshot[];
  onChanged(): void;
  onRetryLoad(): void;
}) {
  const { messages } = useI18n();
  const [actionDeliveryId, setActionDeliveryId] = useState<string | null>(null);
  const [confirmCancelDeliveryId, setConfirmCancelDeliveryId] = useState<
    string | null
  >(null);
  const [actionResult, setActionResult] = useState<{
    deliveryId: string;
    tone: "pending" | "success" | "warning" | "error";
    message: string;
  } | null>(null);
  const actionGeneration = useRef(0);
  useEffect(
    () => () => {
      actionGeneration.current += 1;
    },
    [],
  );
  const contactNames = useMemo(
    () =>
      new Map(
        contacts.map((contact) => [
          contact.accountId,
          contact.profile?.displayName ?? shortId(contact.accountId),
        ]),
      ),
    [contacts],
  );
  const chronology = useMemo(
    () =>
      mergeActivityChronology(
        items ?? [],
        providerItems ?? [],
        MAX_ACTIVITY_ITEMS,
      ),
    [items, providerItems],
  );

  async function runAction(item: ActivityItemSnapshot, action: "retry" | "cancel") {
    if (actionDeliveryId !== null) return;
    setConfirmCancelDeliveryId(null);
    const generation = actionGeneration.current + 1;
    actionGeneration.current = generation;
    setActionDeliveryId(item.deliveryId);
    setActionResult({
      deliveryId: item.deliveryId,
      tone: "pending",
      message:
        action === "retry"
          ? messages.activity.retryPending
          : messages.activity.cancelPending,
    });
    try {
      if (action === "retry") {
        const response = await retryDelivery(item.peerAccountId, item.deliveryId);
        if (actionGeneration.current !== generation) return;
        setActionResult({
          deliveryId: item.deliveryId,
          tone: response.delivered > 0 ? "success" : "pending",
          message: messages.activity.retryResult(
            response.delivered,
            response.deferred,
          ),
        });
      } else {
        const response = await cancelDelivery(item.peerAccountId, item.deliveryId);
        if (actionGeneration.current !== generation) return;
        setActionResult({
          deliveryId: item.deliveryId,
          tone: response.mailboxDelete === "failed" ? "warning" : "success",
          message: messages.activity.cancelResult(
            response.state,
            response.mailboxDelete,
          ),
        });
      }
      onChanged();
    } catch (error) {
      if (actionGeneration.current !== generation) return;
      setActionResult({
        deliveryId: item.deliveryId,
        tone: "error",
        message: messages.activity.actionError(commandErrorCode(error)),
      });
    } finally {
      if (actionGeneration.current === generation) {
        setActionDeliveryId(null);
      }
    }
  }

  return (
    <div className="activity-scroll" data-utility-scroll-owner="true">
      {items === null && errorCode === null && (
        <div
          className="activity-skeleton-row"
          role="status"
          aria-label={messages.common.loading}
        >
          <span className="hub-visually-hidden">{messages.common.loading}</span>
          <HubSkeleton shape="avatar" />
          <span className="activity-skeleton-copy" aria-hidden="true">
            <HubSkeleton shape="line" width="medium" />
            <HubSkeleton shape="line" width="long" />
          </span>
        </div>
      )}
      {errorCode !== null && (
        <div className="activity-sidebar-error" role="alert">
          <AlertIcon aria-hidden="true" size={17} />
          <span>{messages.activity.error(errorCode)}</span>
          <HubButton
            type="button"
            variant="quiet"
            size="compact"
            onClick={onRetryLoad}
          >
            {messages.common.retry}
          </HubButton>
        </div>
      )}
      {items !== null &&
        items.length === 0 &&
        providerItems !== null &&
        providerItems.length === 0 &&
        errorCode === null && (
        <p className="activity-sidebar-empty">{messages.activity.empty}</p>
      )}
      {items !== null && chronology.length > 0 && (
        <ol className="activity-list">
          {chronology.map((entry) =>
            entry.kind === "delivery" ? (
              <ActivityItem
                key={entry.stableId}
                item={entry.item}
                peerName={
                  contactNames.get(entry.item.peerAccountId) ??
                  shortId(entry.item.peerAccountId)
                }
                actionPending={actionDeliveryId === entry.item.deliveryId}
                actionsDisabled={actionDeliveryId !== null}
                cancelConfirmation={
                  confirmCancelDeliveryId === entry.item.deliveryId
                }
                actionResult={
                  actionResult?.deliveryId === entry.item.deliveryId
                    ? actionResult
                    : null
                }
                onRetry={() => void runAction(entry.item, "retry")}
                onCancel={() =>
                  setConfirmCancelDeliveryId(entry.item.deliveryId)
                }
                onConfirmCancel={() =>
                  void runAction(entry.item, "cancel")
                }
                onDismissCancel={() => setConfirmCancelDeliveryId(null)}
              />
            ) : (
              <ProviderActivityItem
                key={entry.stableId}
                item={entry.item}
              />
            ),
          )}
        </ol>
      )}
    </div>
  );
}
