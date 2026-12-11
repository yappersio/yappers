import { Bell } from "lucide-react";
import {
  useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type MouseEvent,
} from "react";
import { useStore } from "zustand";
import { useShallow } from "zustand/react/shallow";
import { useVirtualizer } from "@tanstack/react-virtual";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { isRendered } from "../../shared/browser/isRendered";
import { useI18n } from "../../i18n/I18nProvider";
import { acknowledgeInbox, inboxStore } from "./inboxStore";
import { inboxTimeGroup, inboxUnread, type InboxItem } from "./inboxModel";
import { inboxKindEnabled } from "./inboxRegistry";
import { inboxPreferencesStore } from "./inboxPreferences";
import { inboxCopy } from "./inboxCopy";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import type { ContactSnapshot } from "../../bridge/backend";
import {
  memberNamesFromEntries, selectMemberEntries,
} from "../../features/people/personName";
import {
  scopedSpaceQueryStore,
  type ScopedQueryEntry,
} from "../../features/scopedSpaces/scopedSpaceQueryStore";
import {
  conversationStore,
  type ConversationEntry,
} from "../../features/messages/conversationStore";
import { notificationPreferencesStore } from "./notificationPreferences";
import { resolveInboxActor } from "./inboxActor";
import { inboxContexts } from "./inboxContext";
import { nextInboxOrder, inboxPageWindow, nextInboxPage } from "./inboxOrder";
import { InboxRow } from "./InboxRow";
import { useInboxActions } from "./useInboxActions";
import "./inboxCentre.css";

const noContacts: readonly ContactSnapshot[] = [];
const noQueries: Record<string, ScopedQueryEntry> = {};
const noConversations: Record<string, ConversationEntry> = {};
/** m42: the panel opens on the newest page; the rest follows only when asked. */
export const INBOX_PAGE_SIZE = 40;

/** The bell, or the header menu holding it while the nav has no room for it. */
function inboxOpener(origin: HTMLElement | null): HTMLElement | null {
  return [origin, ...document.querySelectorAll<HTMLElement>(
    "[data-inbox-bell], [data-inbox-origin] button",
  )].find((node) => node && isRendered(node)) ?? null;
}
export function openInbox(origin: HTMLElement | null = null) {
  const opener = inboxOpener(origin);
  opener?.focus({ preventScroll: true });
  inboxStore.setState({ open: true, opener });
}
export function useInboxUnreadCount() {
  const document = useStore(inboxStore, (s) => s.document);
  const preferences = useStore(inboxPreferencesStore, (s) => s.preferences);
  return document.items.filter(
    (item) => inboxUnread(item) && inboxKindEnabled(item.kind, preferences),
  ).length;
}

/** Every bell's one name (shown, spoken and listed) and its dialog bindings. */
export function useInboxBell() {
  const title = inboxCopy(useI18n().locale).title;
  const open = useStore(inboxStore, (s) => s.open);
  const ready = useStore(inboxStore, (s) => s.ready);
  const count = useInboxUnreadCount();
  return { title, count, props: {
    "aria-label": `${title}${count ? ` (${count})` : ""}`,
    "aria-haspopup": "dialog",
    "aria-expanded": open,
    "data-inbox-bell": "",
    "data-inbox-count": count,
    "data-inbox-ready": ready ? "true" : "false",
    onClick: (event: MouseEvent<HTMLElement>) => {
      if (open) inboxStore.setState({ open: false });
      else openInbox(event.currentTarget);
    },
  } as const };
}

export function MobileInboxBell() {
  const { count, props: { "aria-label": label, ...props } } = useInboxBell();
  return (
    <HubIconButton className="inbox-bell mobile-inbox-bell" label={label} {...props}
      icon={<span className="inbox-bell-glyph"><Bell size={22} aria-hidden="true" />
        {count > 0 && <HubBadge className="inbox-unread-badge" kind="attention" tone="danger"
          emphasis="solid" size="xs" value={count} format={(n) => (n > 9 ? "9+" : String(n))} />}
      </span>} />
  );
}

export function InboxCentre({ accountId }: { accountId: string }) {
  const open = useStore(inboxStore, (s) => s.open);
  const opener = useStore(inboxStore, (s) => s.opener);
  const { messages } = useI18n();
  const navigated = useRef(false);
  useEffect(() => {
    if (open) navigated.current = false;
  }, [open]);
  return (
    <HubDialog
      open={open}
      onClose={() => inboxStore.setState({ open: false })}
      title={<InboxTitle />}
      headerActions={<InboxMarkAll />}
      closeLabel={messages.common.close}
      size="md"
      mobilePresentation="compact"
      morphFrom={opener}
      initialFocus="close"
      returnFocus={() => !navigated.current}
      focusFallback={() => inboxOpener(null)}
      contentProps={{ "data-inbox-centre": "", "data-inbox-sheet": "" }}
    >
      <InboxContents
        accountId={accountId}
        onNavigate={() => {
          navigated.current = true;
        }}
      />
    </HubDialog>
  );
}
function InboxTitle() {
  return <>{inboxCopy(useI18n().locale).title}</>;
}
/** The one bulk action lives in the header, so the list starts right under the title. */
function InboxMarkAll() {
  const items = useStore(inboxStore, (s) => s.document.items);
  const preferences = useStore(inboxPreferencesStore, (s) => s.preferences);
  const { locale } = useI18n();
  if (items.length === 0) return null;
  return (
    <HubButton
      variant="ghost"
      size="sm"
      disabled={!items.some((item) => inboxUnread(item) && inboxKindEnabled(item.kind, preferences))}
      onClick={() => acknowledgeInbox()}
    >
      {inboxCopy(locale).markAll}
    </HubButton>
  );
}
function InboxContents({ accountId, onNavigate }: { accountId: string; onNavigate(): void }) {
  const items = useStore(inboxStore, (s) => s.document.items);
  const failed = useStore(inboxStore, (s) => s.saveFailed);
  const preferences = useStore(inboxPreferencesStore, (s) => s.preferences);
  const { locale, localeTag, messages } = useI18n();
  const text = inboxCopy(locale);
  const contacts = useStore(canonicalStore, (state) => {
    const account = state.loadState.kind === "ready" ? state.loadState.snapshot.account : null;
    return account?.state === "ready" && account.accountId === accountId
      ? account.contacts : noContacts;
  });
  const entries = useStore(scopedSpaceQueryStore, (state) =>
    state.accountId === accountId ? state.entries : noQueries,
  );
  const showContent = useStore(notificationPreferencesStore, (s) => s.preferences.showContent);
  const conversations = useStore(conversationStore, (state) =>
    state.accountId === accountId && showContent ? state.entries : noConversations,
  );
  const contactsById = useMemo(
    () => new Map(contacts.map((contact) => [contact.accountId, contact])), [contacts],
  );
  const memberEntries = useStore(scopedSpaceQueryStore, useShallow((state) =>
    selectMemberEntries(state.accountId === accountId ? state.entries : noQueries),
  ));
  const members = useMemo(() => memberNamesFromEntries(memberEntries), [memberEntries]);
  const unknownActor = messages.notifications.toast.unknownActor;
  const visible = useMemo(
    () => items.filter((item) => inboxKindEnabled(item.kind, preferences)),
    [items, preferences],
  );
  // Snapshot the newest order once per window; resolution never moves the row under a finger.
  const sorted = useMemo(
    () => [...visible].sort((a, b) => b.at - a.at),
    [visible],
  );
  const [pageSize, setPageSize] = useState(INBOX_PAGE_SIZE);
  const [loadOlder, setLoadOlder] = useState(false);
  const page = useMemo(() => inboxPageWindow(sorted, pageSize), [sorted, pageSize]);
  const stableOrder = useRef<string[]>([]);
  // Rows draw in the held order, so names and contexts follow those rows, not the newest page.
  const loaded = useMemo(() => {
    const ids = sorted.map((item) => item.id);
    stableOrder.current = nextInboxOrder(stableOrder.current, ids);
    const index = new Map(sorted.map((item) => [item.id, item]));
    return stableOrder.current.slice(0, page.rows.length).map((id) => index.get(id)!);
  }, [sorted, page]);
  const actors = useMemo(() => new Map(loaded.map((item) => {
    const actor = resolveInboxActor(item, contactsById, members);
    return [item.id, actor.name ? actor
      : { ...actor, name: unknownActor, unknown: actor.peer !== undefined }];
  })), [loaded, contactsById, members, unknownActor]);
  const contexts = useMemo(
    () => inboxContexts(loaded, entries, conversations, accountId, showContent),
    [loaded, entries, conversations, accountId, showContent],
  );
  const [now, setNow] = useState(Date.now);
  const { busy, jump, act, passwordPrompt } = useInboxActions(accountId, onNavigate);
  const scroll = useRef<HTMLDivElement>(null);
  const [scrolled, setScrolled] = useState(false);
  const pendingFocus = useRef<string | null>(null);
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 60_000);
    return () => window.clearInterval(timer);
  }, []);
  useEffect(() => {
    setPageSize(INBOX_PAGE_SIZE);
    setLoadOlder(false);
  }, [accountId]);
  const ordered = useMemo(() => {
    type Row =
      | { type: "heading"; id: string; text: string }
      | { type: "item"; id: string; item: InboxItem }
      | { type: "more"; id: "more" };
    const groups = ["today", "earlier", "older"] as const;
    const rows: Row[] = groups.flatMap((group) => {
      const groupRows = loaded.filter((item) => inboxTimeGroup(item.at, now) === group);
      return groupRows.length
        ? [
            { type: "heading" as const, id: group, text: text[group] },
            ...groupRows.map((item) => ({ type: "item" as const, id: item.id, item })),
          ]
        : [];
    });
    if (page.more) rows.push({ type: "more", id: "more" });
    return rows;
  }, [loaded, page, now, locale]);
  const positions = useMemo(() => {
    const byId = new Map<string, number>();
    for (const entry of ordered) {
      if (entry.type === "item") byId.set(entry.id, byId.size + 1);
    }
    return { byId, total: byId.size };
  }, [ordered]);
  const virtual = useVirtualizer({
    count: ordered.length,
    getScrollElement: () => scroll.current,
    estimateSize: (index) => {
      const entry = ordered[index];
      return entry?.type === "heading" ? 32 : entry?.type === "more" ? 48 : 56;
    },
    getItemKey: (index) => `${ordered[index].type}:${ordered[index].id}`,
    overscan: 5,
    // Preserve a reading anchor on prepend; at the top, show fresh news immediately.
    anchorTo: scrolled ? "end" : "start",
    followOnAppend: false,
  });
  function loadMore() {
    setLoadOlder(true);
    setPageSize((size) => nextInboxPage(size, sorted.length, INBOX_PAGE_SIZE));
  }
  function onListScroll() {
    const element = scroll.current;
    if (element === null) return;
    setScrolled(element.scrollTop > 0);
    if (!loadOlder || !page.more) return;
    // After the first ask, one more page follows each time the end is reached.
    if (element.scrollHeight - element.scrollTop - element.clientHeight > 48) return;
    setPageSize((size) => nextInboxPage(size, sorted.length, INBOX_PAGE_SIZE));
  }
  useLayoutEffect(() => {
    if (!pendingFocus.current) return;
    const row = [
      ...(scroll.current?.querySelectorAll<HTMLElement>("[data-inbox-item]") ?? []),
    ].find((row) => row.dataset.inboxItem === pendingFocus.current);
    if (row) {
      row.focus({ preventScroll: true });
      pendingFocus.current = null;
    }
  });
  function keyboard(event: KeyboardEvent) {
    if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
    const row = (event.target as HTMLElement).closest<HTMLElement>("[data-inbox-index]");
    if (!row) return;
    event.preventDefault();
    const indices = ordered.flatMap((entry, index) => (entry.type === "item" ? [index] : []));
    const position = indices.indexOf(Number(row.dataset.inboxIndex));
    const target =
      event.key === "Home"
        ? indices[0]
        : event.key === "End"
          ? indices.at(-1)
          : indices[
              Math.max(
                0,
                Math.min(indices.length - 1, position + (event.key === "ArrowDown" ? 1 : -1)),
              )
            ];
    if (target === undefined) return;
    const rendered = scroll.current?.querySelector<HTMLElement>(`[data-inbox-index="${target}"]`);
    if (rendered) {
      rendered.focus();
      return;
    }
    pendingFocus.current = ordered[target].id;
    virtual.scrollToIndex(target, { align: "auto" });
  }
  return (
    <div className="inbox-centre-layout">
      {failed && (
        <p className="inbox-save-error" role="status">
          {text.storage}
        </p>
      )}
      <div
        ref={scroll}
        className="inbox-scroll"
        role="feed"
        aria-label={text.title}
        onKeyDown={keyboard}
        onScroll={onListScroll}
      >
        {ordered.length === 0 ? (
          <HubEmptyState kind="nothing-needs-you" size="page" title={text.empty} />
        ) : (
          <div style={{ height: virtual.getTotalSize(), position: "relative", width: "100%" }}>
            {virtual.getVirtualItems().map((row) => {
              const entry = ordered[row.index];
              return (
                <div
                  key={row.key}
                  data-index={row.index}
                  ref={virtual.measureElement}
                  style={{
                    position: "absolute",
                    top: 0,
                    left: 0,
                    width: "100%",
                    transform: `translateY(${row.start}px)`,
                  }}
                >
                  {entry.type === "heading" ? (
                    <h3 className="inbox-group">{entry.text}</h3>
                  ) : entry.type === "more" ? (
                    <div className="inbox-more">
                      <HubButton variant="ghost" size="sm" onClick={loadMore}>
                        {text.allNotifications}
                      </HubButton>
                    </div>
                  ) : (
                    <InboxRow
                      item={entry.item}
                      index={row.index}
                      actor={actors.get(entry.id)!}
                      context={contexts.get(entry.id) ?? ""}
                      position={positions.byId.get(entry.id)!}
                      total={positions.total}
                      now={now}
                      localeTag={localeTag}
                      busy={busy === entry.item.id}
                      disabled={busy !== null}
                      onOpen={() => jump(entry.item)}
                      onAction={(actor, negative) => void act(entry.item, actor, negative)}
                    />
                  )}
                </div>
              );
            })}
          </div>
        )}
      </div>
      {passwordPrompt}
    </div>
  );
}
