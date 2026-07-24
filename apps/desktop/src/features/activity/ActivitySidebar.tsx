import {
  ChevronLeft,
  ChevronRight,
  CircleAlert,
  CircleHelp,
  History,
  LoaderCircle,
  X,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState, type RefObject } from "react";

import {
  cancelDelivery,
  commandErrorCode,
  getActivityPage,
  getRecentActivity,
  retryDelivery,
  type ActivityCursorSnapshot,
  type ActivityItemSnapshot,
  type ContentProviderActivitySnapshot,
  type ContactSnapshot,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import { GlassSurface } from "../../shared/ui/material/Surfaces";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { ActivityItem, ProviderActivityItem } from "./ActivityItems";

const POLL_INTERVAL_MS = 3_000;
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
  const [items, setItems] = useState<ActivityItemSnapshot[] | null>(null);
  const [providerItems, setProviderItems] = useState<ContentProviderActivitySnapshot[] | null>(null);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const [reloadToken, setReloadToken] = useState(0);

  useEffect(() => {
    let disposed = false;
    let pollTimer: number | undefined;

    async function refresh() {
      try {
        const response = await getRecentActivity();
        if (disposed) return;
        setItems(response.items.slice(0, MAX_ACTIVITY_ITEMS));
        setProviderItems(response.providerItems.slice(0, MAX_ACTIVITY_ITEMS));
        setErrorCode(null);
      } catch (error) {
        if (!disposed) setErrorCode(commandErrorCode(error));
      } finally {
        if (!disposed) {
          pollTimer = window.setTimeout(() => void refresh(), POLL_INTERVAL_MS);
        }
      }
    }

    void refresh();
    return () => {
      disposed = true;
      if (pollTimer !== undefined) window.clearTimeout(pollTimer);
    };
  }, [reloadToken, revision]);

  return (
    <GlassSurface
      as="aside"
      material="floating"
      id="activity-sidebar"
      className="activity-sidebar"
      aria-labelledby="activity-sidebar-title"
    >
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
            <X aria-hidden="true" size={18} />
          </button>
        </div>
      </header>

      <ActivityBody
        items={items}
        providerItems={providerItems}
        errorCode={errorCode}
        contacts={contacts}
        onChanged={() => setReloadToken((value) => value + 1)}
        onError={setErrorCode}
      />
    </GlassSurface>
  );
}

export function ActivityHistory({ revision, contacts, onClose }: ActivityProps) {
  const { messages } = useI18n();
  const dialogRef = useRef<HTMLElement>(null);
  const [cursor, setCursor] = useState<ActivityCursorSnapshot | null>(null);
  const [backStack, setBackStack] = useState<(ActivityCursorSnapshot | null)[]>([]);
  const [nextCursor, setNextCursor] = useState<ActivityCursorSnapshot | null>(null);
  const [items, setItems] = useState<ActivityItemSnapshot[] | null>(null);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const [reloadToken, setReloadToken] = useState(0);

  useEffect(() => {
    let disposed = false;
    let pollTimer: number | undefined;

    async function refresh() {
      try {
        const response = await getActivityPage(cursor);
        if (disposed) return;
        setItems(response.items);
        setNextCursor(response.nextCursor);
        setErrorCode(null);
      } catch (error) {
        if (!disposed) setErrorCode(commandErrorCode(error));
      } finally {
        if (!disposed) {
          pollTimer = window.setTimeout(() => void refresh(), POLL_INTERVAL_MS);
        }
      }
    }

    setItems(null);
    void refresh();
    return () => {
      disposed = true;
      if (pollTimer !== undefined) window.clearTimeout(pollTimer);
    };
  }, [cursor, reloadToken, revision]);

  useDialogFocusTrap(dialogRef);

  function nextPage() {
    if (nextCursor === null) return;
    setBackStack((stack) => [...stack, cursor]);
    setCursor(nextCursor);
  }

  function previousPage() {
    const previous = backStack.at(-1);
    if (previous === undefined) return;
    setBackStack((stack) => stack.slice(0, -1));
    setCursor(previous);
  }

  return (
    <div className="activity-history-backdrop">
      <section
        ref={dialogRef}
        className="activity-history"
        role="dialog"
        aria-modal="true"
        aria-labelledby="activity-history-title"
      >
        <header className="activity-sidebar-header">
          <div>
            <h2 id="activity-history-title">{messages.activity.allActivity}</h2>
            <span>{messages.activity.pageSummary(backStack.length + 1, 100)}</span>
          </div>
          <button
            className="icon-button compact-icon-button"
            type="button"
            onClick={onClose}
            aria-label={messages.activity.closeHistory}
            title={messages.common.close}
            autoFocus
          >
            <X aria-hidden="true" size={18} />
          </button>
        </header>

        <ActivityBody
          items={items}
          providerItems={[]}
          errorCode={errorCode}
          contacts={contacts}
          onChanged={() => setReloadToken((value) => value + 1)}
          onError={setErrorCode}
        />

        <footer className="activity-history-pagination">
          <button type="button" onClick={previousPage} disabled={backStack.length === 0}>
            <ChevronLeft aria-hidden="true" size={16} />
            {messages.activity.previous}
          </button>
          <span>{backStack.length + 1}</span>
          <button type="button" onClick={nextPage} disabled={nextCursor === null}>
            {messages.activity.next}
            <ChevronRight aria-hidden="true" size={16} />
          </button>
        </footer>
      </section>
    </div>
  );
}

function ActivityBody({
  items,
  providerItems,
  errorCode,
  contacts,
  onChanged,
  onError,
}: {
  items: ActivityItemSnapshot[] | null;
  providerItems: ContentProviderActivitySnapshot[] | null;
  errorCode: string | null;
  contacts: ContactSnapshot[];
  onChanged(): void;
  onError(code: string | null): void;
}) {
  const { messages } = useI18n();
  const [actionDeliveryId, setActionDeliveryId] = useState<string | null>(null);
  const [actionNotice, setActionNotice] = useState<string | null>(null);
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

  async function runAction(item: ActivityItemSnapshot, action: "retry" | "cancel") {
    if (actionDeliveryId !== null) return;
    if (
      action === "cancel" &&
      !window.confirm(messages.activity.confirmCancel)
    ) {
      return;
    }
    setActionDeliveryId(item.deliveryId);
    setActionNotice(null);
    try {
      if (action === "retry") {
        await retryDelivery(item.peerAccountId, item.deliveryId);
      } else {
        const response = await cancelDelivery(item.peerAccountId, item.deliveryId);
        if (response.mailboxDelete === "failed") {
          setActionNotice(
            messages.activity.remoteCopyDeleteFailed,
          );
        }
      }
      onError(null);
      onChanged();
    } catch (error) {
      onError(commandErrorCode(error));
    } finally {
      setActionDeliveryId(null);
    }
  }

  return (
    <div className="activity-scroll">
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
        <p className="activity-sidebar-error" role="alert">
          <CircleAlert aria-hidden="true" size={17} />
          {messages.activity.error(errorCode)}
        </p>
      )}
      {actionNotice !== null && (
        <p className="activity-sidebar-warning" role="alert">
          <CircleAlert aria-hidden="true" size={17} />
          {actionNotice}
        </p>
      )}
      {items !== null &&
        items.length === 0 &&
        providerItems !== null &&
        providerItems.length === 0 &&
        errorCode === null && (
        <p className="activity-sidebar-empty">{messages.activity.empty}</p>
      )}
      {items !== null && items.length > 0 && (
        <ol className="activity-list">
          {items.map((item) => (
            <ActivityItem
              key={`${item.deliveryId}:${item.deliveryRevision}`}
              item={item}
              peerName={contactNames.get(item.peerAccountId) ?? shortId(item.peerAccountId)}
              actionPending={actionDeliveryId === item.deliveryId}
              actionsDisabled={actionDeliveryId !== null}
              onRetry={() => void runAction(item, "retry")}
              onCancel={() => void runAction(item, "cancel")}
            />
          ))}
        </ol>
      )}
      {providerItems !== null && providerItems.length > 0 && (
        <section className="provider-activity" aria-labelledby="provider-activity-title">
          <h3 id="provider-activity-title">{messages.activity.providerTitle}</h3>
          <ol className="activity-list">
            {providerItems.map((item) => (
              <ProviderActivityItem key={item.sequence} item={item} />
            ))}
          </ol>
        </section>
      )}
    </div>
  );
}

function useDialogFocusTrap(dialogRef: RefObject<HTMLElement | null>) {
  useEffect(() => {
    function trapFocus(event: KeyboardEvent) {
      if (event.key !== "Tab") return;
      const dialog = dialogRef.current;
      if (dialog === null) return;
      const focusable = Array.from(
        dialog.querySelectorAll<HTMLElement>(
          'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
        ),
      );
      const first = focusable[0];
      const last = focusable.at(-1);
      if (first === undefined || last === undefined) return;
      if (!dialog.contains(document.activeElement)) {
        event.preventDefault();
        first.focus();
      } else if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      }
    }

    document.addEventListener("keydown", trapFocus);
    return () => document.removeEventListener("keydown", trapFocus);
  }, [dialogRef]);
}
