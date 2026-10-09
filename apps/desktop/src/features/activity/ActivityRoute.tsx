import { AlertIcon } from "../../shared/ui/icons/HubIcons";
import { useEffect, useMemo, useRef, useState } from "react";

import { ContextSlot, StageHeaderSlot, StageNoticeSlot, useContextColumn } from "../../app/shell/RegionSlots";
import { useStageNotices } from "../../app/shell/StageFrame";
import type { ActivityCursorSnapshot, AppSnapshot, ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSkeleton, HubSkeletonGroup } from "../../shared/ui/primitive/HubSkeleton";
import { HubStatus, type HubStatusVariant } from "../../shared/ui/primitive/HubStatus";
import { ActivityDetails } from "./ActivityDetails";
import { ActivityFilterPanel } from "./ActivityFilterPanel";
import { ActivityRow } from "./ActivityItems";
import { ActivityTraffic } from "./ActivityTraffic";
import { ActivityWaitingGroup } from "./ActivityWaitingGroup";
import { groupWaitingActivity } from "./activityDeliveryModel";
import { activityQueryAdapter } from "./ActivityQueryAdapter";
import { filterLoadedActivity, initialActivityFilters } from "./activityFilters";
import { useActivityStore } from "./activityStore";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import "../../mobile/MobileActivity.css";

/** design-system 10.1: loading skeletons wait this long before they show. */
const SKELETON_DELAY_MS = 150;
const SKELETON_ROWS = 8;

export function ActivityRoute({
  revision,
  contacts,
  networkState,
}: {
  revision: number;
  contacts: ContactSnapshot[];
  networkState: AppSnapshot["backend"]["network"]["state"];
}) {
  const { messages } = useI18n();
  const context = useContextColumn();
  const page = useActivityStore((state) => state.page);
  const [cursor, setCursor] = useState<ActivityCursorSnapshot | null>(null);
  const [backStack, setBackStack] = useState<(ActivityCursorSnapshot | null)[]>([]);
  const [filters, setFilters] = useState(initialActivityFilters);
  const [selectedDeliveryId, setSelectedDeliveryId] = useState<string | null>(null);
  const previousButton = useRef<HTMLButtonElement>(null);
  const nextButton = useRef<HTMLButtonElement>(null);
  const paginationFocus = useRef<"previous" | "next" | null>(null);
  const loadedItems = page.items ?? [];
  const visibleItems = useMemo(() => filterLoadedActivity(loadedItems, filters), [filters, loadedItems]);
  const stream = useMemo(() => groupWaitingActivity(visibleItems), [visibleItems]);
  const contactNames = useMemo(
    () => new Map(contacts.map((contact) => [contact.accountId, contact.profile?.displayName ?? shortId(contact.accountId)])),
    [contacts],
  );

  // The notice line is reserved only while a refresh failed: a healthy stream starts right under
  // its header (the spacing standard, THEME2).
  useStageNotices(page.status === "degraded");

  useEffect(() => {
    void activityQueryAdapter.openPage(cursor, revision);
    return () => activityQueryAdapter.closePage();
  }, []);

  useEffect(() => {
    void activityQueryAdapter.invalidatePage(cursor, revision);
  }, [cursor, revision]);

  useEffect(() => {
    if (page.status !== "ready" || paginationFocus.current === null) return;
    const target = paginationFocus.current === "previous" ? previousButton.current : nextButton.current;
    paginationFocus.current = null;
    target?.focus({ preventScroll: true });
  }, [page.status, page.responseRevision, cursor]);

  // Explicit filter/page changes close a removed target. A delivery settling during
  // its own action keeps its current details long enough to show the exact result.
  useEffect(() => {
    if (selectedDeliveryId === null) return;
    if (!visibleItems.some((item) => item.deliveryId === selectedDeliveryId)) {
      setSelectedDeliveryId(null);
    }
  }, [filters, cursor]);

  useEffect(() => {
    if (selectedDeliveryId !== null && page.items !== null &&
      !loadedItems.some((item) => item.deliveryId === selectedDeliveryId)) setSelectedDeliveryId(null);
  }, [selectedDeliveryId, loadedItems, page.items]);

  function nextPage() {
    if (page.nextCursor === null) return;
    paginationFocus.current = "previous";
    setBackStack((stack) => [...stack, cursor]);
    setCursor(page.nextCursor);
  }

  function previousPage() {
    const previous = backStack.at(-1);
    if (previous === undefined) return;
    paginationFocus.current = "next";
    setBackStack((stack) => stack.slice(0, -1));
    setCursor(previous);
  }

  const selected = loadedItems.find((item) => item.deliveryId === selectedDeliveryId) ?? null;
  const shownSkeleton = useDelayed(page.items === null && page.errorCode === null, SKELETON_DELAY_MS);

  return (
    <>
      {isMobileRuntime() && <div className="mobile-activity-summary" aria-label={messages.activity.allActivity}>
        <ActivityTraffic items={visibleItems} />
        <HubStatus variant={networkStatusVariant(networkState)}>{messages.activity.networkState(networkState)}</HubStatus>
      </div>}
      <ActivityFilterPanel filters={filters} onChange={setFilters} />
      <StageHeaderSlot>
        <div data-scope="activity-header" data-part="root"
          className="hub-has-scope hub-scope-activity-header hub-has-part hub-part-root"
        >
          <h1 data-stage-heading="" id="activity-route-title" data-scope="activity-header" data-part="title" data-type="channel-title"
            className="hub-has-scope hub-scope-activity-header hub-has-part hub-part-title"
          >
            {messages.activity.allActivity}
          </h1>
          <div data-scope="activity-header" data-part="status"
            className="hub-has-scope hub-scope-activity-header hub-has-part hub-part-status"
          >
            <ActivityTraffic items={visibleItems} />
            <HubStatus variant={networkStatusVariant(networkState)}>
              {messages.activity.networkState(networkState)}
            </HubStatus>
          </div>
        </div>
      </StageHeaderSlot>
      <StageNoticeSlot>
        {page.status === "degraded" && page.errorCode !== null && (
          <HubCallout
            tone="warning"
            title={messages.activity.error(page.errorCode)}
            actions={
              <HubButton type="button" variant="quiet" size="compact" onClick={() => void activityQueryAdapter.retryPage()}>
                {messages.common.retry}
              </HubButton>
            }
          >
            <code>{page.errorCode}</code>
          </HubCallout>
        )}
      </StageNoticeSlot>

      <main className="activity-route hub-empty-body" aria-labelledby="activity-route-title">
        {shownSkeleton && (
          <HubSkeletonGroup label={messages.common.loading} className="activity-stream-skeleton">
            {Array.from({ length: SKELETON_ROWS }, (_, index) => (
              <div key={index} className="activity-skeleton-row">
                <HubSkeleton shape="avatar" />
                <span className="activity-skeleton-copy" aria-hidden="true">
                  <HubSkeleton shape="line" width="medium" />
                  <HubSkeleton shape="line" width="long" />
                </span>
              </div>
            ))}
          </HubSkeletonGroup>
        )}

        {page.status === "error" && page.errorCode !== null && (
          <HubEmptyState
            kind="error"
            size="page"
            title={messages.activity.title}
            description={messages.activity.error(page.errorCode)}
            actions={
              <HubButton type="button" onClick={() => void activityQueryAdapter.retryPage()}>
                {messages.common.retry}
              </HubButton>
            }
          />
        )}

        {page.items !== null && page.items.length === 0 && page.errorCode === null && (
          <HubEmptyState kind="no-activity" size="page" description={messages.activity.empty} />
        )}

        {page.items !== null && page.items.length > 0 && visibleItems.length === 0 && (
          <p className="activity-filter-empty">
            <AlertIcon aria-hidden="true" size={17} />
            {messages.activity.noFilterMatches}
          </p>
        )}

        {visibleItems.length > 0 && (
          <ol className="activity-list activity-stream">
            {stream.map((entry) => {
              if (entry.kind === "waiting") return <li key={`waiting:${entry.peerAccountId}`}>
                <ActivityWaitingGroup items={entry.items}
                  peerName={contactNames.get(entry.peerAccountId) ?? shortId(entry.peerAccountId)}
                  morePages={page.nextCursor !== null} selectedDeliveryId={selectedDeliveryId}
                  onSelect={(item) => { setSelectedDeliveryId(item.deliveryId); context.reveal(); }} />
              </li>;
              const item = entry.item;
              const peerName = contactNames.get(item.peerAccountId) ?? shortId(item.peerAccountId);
              return (
                <li key={item.deliveryId}>
                  <button
                    type="button"
                    className="activity-row-trigger"
                    aria-label={messages.activity.openDetails(peerName)}
                    onClick={() => {
                      setSelectedDeliveryId(item.deliveryId);
                      // Selecting an item shows a hidden docked column; it never re-toggles an open one.
                      context.reveal();
                    }}
                  >
                    <ActivityRow
                      item={item}
                      peerName={peerName}
                      selected={item.deliveryId === selectedDeliveryId}
                    />
                  </button>
                </li>
              );
            })}
          </ol>
        )}

        {(!isMobileRuntime() || backStack.length > 0 || page.nextCursor !== null) && <footer className="activity-route-pagination">
          <span className="activity-route-page" data-type="caption">
            {messages.activity.pageNumber(backStack.length + 1)}
          </span>
          <span className="activity-route-pager">
            <HubButton
              ref={previousButton}
              type="button"
              variant="quiet"
              size="sm"
              onClick={previousPage}
              disabled={backStack.length === 0}
            >
              {messages.activity.previous}
            </HubButton>
            <HubButton
              ref={nextButton}
              type="button"
              variant="quiet"
              size="sm"
              onClick={nextPage}
              disabled={page.nextCursor === null}
            >
              {messages.activity.next}
            </HubButton>
          </span>
        </footer>}
      </main>

      {selected !== null && (
        <ContextSlot title={messages.activity.detailsTitle}>
          <ActivityDetails
            key={`${selected.peerAccountId}:${selected.deliveryId}`}
            item={selected}
            peerName={contactNames.get(selected.peerAccountId) ?? shortId(selected.peerAccountId)}
            onChanged={() => void activityQueryAdapter.retryPage()}
          />
        </ContextSlot>
      )}
    </>
  );
}

function networkStatusVariant(state: AppSnapshot["backend"]["network"]["state"]): HubStatusVariant {
  switch (state) {
    case "ready":
      return "success";
    case "starting":
    case "waiting_for_account":
      return "pending";
    case "error":
      return "danger";
    case "stopped":
      return "offline";
    case "unconfigured":
      return "info";
  }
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
