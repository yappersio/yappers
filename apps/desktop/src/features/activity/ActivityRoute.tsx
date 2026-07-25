import { Filter, Network } from "lucide-react";
import { AlertIcon } from "../../shared/ui/icons/HubIcons";
import { useEffect, useMemo, useRef, useState } from "react";

import type {
  ActivityCursorSnapshot,
  AppSnapshot,
  ContactSnapshot,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { ActivityBody } from "./ActivitySidebar";
import { activityQueryAdapter } from "./ActivityQueryAdapter";
import {
  filterLoadedActivity,
  initialActivityFilters,
  type ActivityDirectionFilter,
  type ActivityKindFilter,
  type ActivityStateFilter,
} from "./activityFilters";
import { useActivityStore } from "./activityStore";
import { TrafficCurrent } from "./TrafficCurrent";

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
  const page = useActivityStore((state) => state.page);
  const [cursor, setCursor] = useState<ActivityCursorSnapshot | null>(null);
  const [backStack, setBackStack] = useState<
    (ActivityCursorSnapshot | null)[]
  >([]);
  const [filters, setFilters] = useState(initialActivityFilters);
  const previousButton = useRef<HTMLButtonElement>(null);
  const nextButton = useRef<HTMLButtonElement>(null);
  const paginationFocus = useRef<"previous" | "next" | null>(null);
  const loadedItems = page.items ?? [];
  const visibleItems = useMemo(
    () => filterLoadedActivity(loadedItems, filters),
    [filters, loadedItems],
  );

  useEffect(() => {
    void activityQueryAdapter.openPage(cursor, revision);
    return () => activityQueryAdapter.closePage();
  }, []);

  useEffect(() => {
    void activityQueryAdapter.invalidatePage(cursor, revision);
  }, [cursor, revision]);

  useEffect(() => {
    if (page.status !== "ready" || paginationFocus.current === null) return;
    const target =
      paginationFocus.current === "previous"
        ? previousButton.current
        : nextButton.current;
    paginationFocus.current = null;
    target?.focus({ preventScroll: true });
  }, [page.status, page.responseRevision, cursor]);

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

  return (
    <section className="activity-route" aria-labelledby="activity-route-title">
      <header className="activity-route-header">
        <h1 className="hub-visually-hidden" id="activity-route-title">
          {messages.activity.allActivity}
        </h1>
        <TrafficCurrent items={visibleItems} />
        <div className="activity-network-state">
          <Network aria-hidden="true" size={18} />
          <span>{messages.activity.networkState(networkState)}</span>
        </div>
      </header>

      <details className="activity-filter-disclosure">
        <summary>
          <Filter aria-hidden="true" size={17} />
          {messages.activity.filters}
        </summary>
        <div
          className="activity-route-filters"
          aria-label={messages.activity.filters}
        >
          <label>
            <span>{messages.activity.directionFilter}</span>
            <select
              value={filters.direction}
              onChange={(event) =>
                setFilters((current) => ({
                  ...current,
                  direction: event.target.value as ActivityDirectionFilter,
                }))
              }
            >
              <option value="all">{messages.activity.filterAll}</option>
              <option value="incoming">{messages.activity.filterIncoming}</option>
              <option value="outgoing">{messages.activity.filterOutgoing}</option>
            </select>
          </label>
          <label>
            <span>{messages.activity.kindFilter}</span>
            <select
              value={filters.kind}
              onChange={(event) =>
                setFilters((current) => ({
                  ...current,
                  kind: event.target.value as ActivityKindFilter,
                }))
              }
            >
              <option value="all">{messages.activity.filterAll}</option>
              <option value="delivery">{messages.activity.filterDelivery}</option>
              <option value="friend-control">
                {messages.activity.filterFriendControl}
              </option>
            </select>
          </label>
          <label>
            <span>{messages.activity.stateFilter}</span>
            <select
              value={filters.state}
              onChange={(event) =>
                setFilters((current) => ({
                  ...current,
                  state: event.target.value as ActivityStateFilter,
                }))
              }
            >
              <option value="all">{messages.activity.filterAll}</option>
              {activityStates.map((state) => (
                <option key={state} value={state}>
                  {messages.activity.state(state)}
                </option>
              ))}
            </select>
          </label>
          <label className="activity-attention-filter">
            <input
              type="checkbox"
              checked={filters.needsAttention}
              onChange={(event) =>
                setFilters((current) => ({
                  ...current,
                  needsAttention: event.target.checked,
                }))
              }
            />
            <span>{messages.activity.needsAttention}</span>
          </label>
          {filters !== initialActivityFilters && (
            <HubButton
              type="button"
              variant="quiet"
              size="compact"
              onClick={() => setFilters(initialActivityFilters)}
            >
              {messages.activity.clearFilters}
            </HubButton>
          )}
        </div>
      </details>

      {page.items !== null && page.items.length > 0 && visibleItems.length === 0 && (
        <p className="activity-filter-empty">
          <AlertIcon aria-hidden="true" size={17} />
          {messages.activity.noFilterMatches}
        </p>
      )}

      <div className="activity-route-stream">
        <ActivityBody
          items={page.items === null ? null : visibleItems}
          providerItems={
            page.items !== null &&
            page.items.length > 0 &&
            visibleItems.length === 0
              ? null
              : []
          }
          errorCode={page.errorCode}
          contacts={contacts}
          onChanged={() => void activityQueryAdapter.retryPage()}
          onRetryLoad={() => void activityQueryAdapter.retryPage()}
        />
      </div>

      <footer className="activity-route-pagination">
        <HubButton
          ref={previousButton}
          type="button"
          variant="quiet"
          onClick={previousPage}
          disabled={backStack.length === 0}
        >
          {messages.activity.previous}
        </HubButton>
        <span>{messages.activity.pageNumber(backStack.length + 1)}</span>
        <HubButton
          ref={nextButton}
          type="button"
          variant="quiet"
          onClick={nextPage}
          disabled={page.nextCursor === null}
        >
          {messages.activity.next}
        </HubButton>
      </footer>
    </section>
  );
}

const activityStates = [
  "sent",
  "pending",
  "retrying",
  "received",
  "failed",
  "expired",
  "unavailable",
  "ignored",
  "blocked",
] as const;
