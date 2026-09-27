import { CircleHelp, History } from "lucide-react";
import { AlertIcon, CloseIcon } from "../../shared/ui/icons/HubIcons";
import { useEffect, useMemo, useState } from "react";

import type { ActivityItemSnapshot, ContentProviderActivitySnapshot, ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubSkeleton, HubSkeletonGroup } from "../../shared/ui/primitive/HubSkeleton";
import { InspectorFrame } from "../../shared/ui/utility/InspectorFrame";
import { ActivityRow, ProviderActivityRow } from "./ActivityItems";
import { activityQueryAdapter } from "./ActivityQueryAdapter";
import { useActivityStore } from "./activityStore";
import { mergeActivityChronology } from "./activityChronology";

const MAX_ACTIVITY_ITEMS = 50;
/** design-system 10.1: loading skeletons wait this long before they show. */
const SKELETON_DELAY_MS = 150;

interface ActivityProps {
  revision: number;
  contacts: ContactSnapshot[];
  onClose(): void;
}

/**
 * The recent-50 inspector (design-system 10.16), reached from the status
 * pill or the Activity icon on any route: read-only rows (retry, cancel and
 * per-item detail belong to the Activity route's own `ActivityDetails`),
 * Help, All activity and Retry load. The status pill's overlay inspector
 * stays on the Utility Layer (P2A-2), so this keeps `InspectorFrame`.
 */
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
            <HubIconButton
              size="compact"
              label={messages.activity.help}
              data-focus-origin="inspector-help-trigger"
              onClick={onHelp}
              icon={<CircleHelp aria-hidden="true" size={18} />}
            />
            <HubIconButton
              size="compact"
              label={messages.activity.showAll}
              onClick={onViewAll}
              icon={<History aria-hidden="true" size={18} />}
            />
            <HubIconButton
              size="compact"
              label={messages.activity.closeActivity}
              onClick={onClose}
              autoFocus
              icon={<CloseIcon aria-hidden="true" size={18} />}
            />
          </div>
        </header>
      }
    >
      <ActivitySidebarBody
        items={recent.items}
        providerItems={recent.providerItems}
        errorCode={recent.errorCode}
        contacts={contacts}
        onRetryLoad={() => void activityQueryAdapter.retryRecent(revision)}
      />
    </InspectorFrame>
  );
}

function ActivitySidebarBody({
  items,
  providerItems,
  errorCode,
  contacts,
  onRetryLoad,
}: {
  items: ActivityItemSnapshot[] | null;
  providerItems: ContentProviderActivitySnapshot[] | null;
  errorCode: string | null;
  contacts: ContactSnapshot[];
  onRetryLoad(): void;
}) {
  const { messages } = useI18n();
  const contactNames = useMemo(
    () =>
      new Map(
        contacts.map((contact) => [contact.accountId, contact.profile?.displayName ?? shortId(contact.accountId)]),
      ),
    [contacts],
  );
  const chronology = useMemo(
    () => mergeActivityChronology(items ?? [], providerItems ?? [], MAX_ACTIVITY_ITEMS),
    [items, providerItems],
  );
  const shown = useDelayed(items === null && errorCode === null, SKELETON_DELAY_MS);

  return (
    <div className="activity-scroll" data-utility-scroll-owner="true">
      {shown && (
        <HubSkeletonGroup label={messages.common.loading}>
          <div className="activity-skeleton-row">
            <HubSkeleton shape="avatar" />
            <span className="activity-skeleton-copy" aria-hidden="true">
              <HubSkeleton shape="line" width="medium" />
              <HubSkeleton shape="line" width="long" />
            </span>
          </div>
        </HubSkeletonGroup>
      )}
      {errorCode !== null && (
        <div className="activity-sidebar-error" role="alert">
          <AlertIcon aria-hidden="true" size={17} />
          <span>{messages.activity.error(errorCode)}</span>
          <HubButton type="button" variant="quiet" size="compact" onClick={onRetryLoad}>
            {messages.common.retry}
          </HubButton>
        </div>
      )}
      {items !== null && items.length === 0 && providerItems !== null && providerItems.length === 0 && errorCode === null && (
        <p className="activity-sidebar-empty">{messages.activity.empty}</p>
      )}
      {items !== null && chronology.length > 0 && (
        <ol className="activity-list">
          {chronology.map((entry) =>
            entry.kind === "delivery" ? (
              <li key={entry.stableId}>
                <ActivityRow
                  item={entry.item}
                  peerName={contactNames.get(entry.item.peerAccountId) ?? shortId(entry.item.peerAccountId)}
                />
              </li>
            ) : (
              <li key={entry.stableId}>
                <ProviderActivityRow item={entry.item} />
              </li>
            ),
          )}
        </ol>
      )}
    </div>
  );
}

/** Delayed reveal so a fast round trip never flashes a skeleton (design-system 10.1). */
function useDelayed(value: boolean, delayMs: number): boolean {
  const [shown, setShown] = useState(false);
  useEffect(() => {
    if (!value) {
      setShown(false);
      return;
    }
    const timer = window.setTimeout(() => setShown(true), delayMs);
    return () => window.clearTimeout(timer);
  }, [value, delayMs]);
  return value && shown;
}
