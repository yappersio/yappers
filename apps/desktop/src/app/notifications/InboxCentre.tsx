import { HubSelect } from "../../shared/ui/overlay/HubSelect";
import { conversationStore, conversationKey } from "../../features/messages/conversationStore";
import { notificationPreferencesStore } from "./notificationPreferences";
import { nextInboxOrder } from "./inboxOrder";
import { applyBackupBuddyStatus } from "../../features/backup/backupBuddyStore";
import {
  Bell,
  Filter,
  Boxes,
  CheckCheck,
  Download,
  MessageCircle,
  Phone,
  ShieldCheck,
  Users,
} from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { useStore } from "zustand";
import { useVirtualizer } from "@tanstack/react-virtual";
import { useNavigate } from "react-router";
import { acceptContact, ignoreContact } from "../../bridge/contactsBridge";
import { scopedApproveJoinRequest, scopedDenyJoinRequest } from "../../bridge/scopedJoinBridge";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import {
  buildConversationRoute,
  buildSpaceChannelRoute,
  buildSpaceRoute,
  productLocationState,
} from "../router/routeDescriptors";
import { useI18n } from "../../i18n/I18nProvider";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { openBackupBuddy } from "../../features/backup/backupBuddyStore";
import { useRootPassword } from "../../features/lock/useRootPassword";
import { backUpToBuddies } from "../../features/settings/accountStateExport";
import { backupBuddyStore } from "../../features/backup/backupBuddyStore";
import { refreshScopedJoins } from "../../features/scopedSpaces/useScopedJoinsOwner";
import { fetchScopedJoinRequests } from "../../features/scopedSpaces/scopedSpaceQueries";
import { scopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { scopedJoinRequestsKey } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { startDmCall } from "../../features/messages/calls/dmCallActions";
import { dmCallStore } from "../../features/messages/calls/dmCallStore";
import { acknowledgeInbox, inboxStore, recordInboxOutcome } from "./inboxStore";
import { actionableInbox, inboxTimeGroup, inboxUnread, type InboxItem } from "./inboxModel";
import { inboxDefinition, inboxKindEnabled, registeredInboxContext } from "./inboxRegistry";
import { inboxPreferencesStore } from "./inboxPreferences";
import { inboxCopy, inboxTitle } from "./inboxCopy";
import "./inboxCentre.css";

let opener: HTMLElement | null = null;
export function openInbox(origin: HTMLElement | null = null) {
  opener = origin ?? document.querySelector<HTMLElement>("[data-inbox-bell]");
  opener?.focus({ preventScroll: true });
  inboxStore.setState({ open: true });
}
export function InboxBell({ mobile = false }: { mobile?: boolean }) {
  const { locale } = useI18n();
  const text = inboxCopy(locale);
  const document = useStore(inboxStore, (s) => s.document);
  const open = useStore(inboxStore, (s) => s.open);
  const preferences = useStore(inboxPreferencesStore, (s) => s.preferences);
  const count = document.items.filter(
    (item) => inboxUnread(item) && inboxKindEnabled(item.kind, preferences),
  ).length;
  return (
    <HubIconButton
      className={
        mobile ? "inbox-bell mobile-inbox-bell" : "inbox-bell hub-scope-sysnav hub-part-item"
      }
      label={`${text.title}${count ? ` (${count})` : ""}`}
      icon={<Bell size={mobile ? 22 : 18} aria-hidden="true" />}
      aria-haspopup="dialog"
      aria-expanded={open}
      data-inbox-bell=""
      onClick={(event) => {
        if (open) inboxStore.setState({ open: false });
        else openInbox(event.currentTarget);
      }}
      badge={
        count > 0 ? (
          <HubBadge
            className="inbox-unread-badge"
            kind="attention"
            tone="danger"
            emphasis="solid"
            size="xs"
            value={count}
            format={(n) => (n > 99 ? "99+" : String(n))}
          />
        ) : undefined
      }
    />
  );
}

export function InboxCentre({ accountId }: { accountId: string }) {
  const open = useStore(inboxStore, (s) => s.open);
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
      closeLabel={messages.common.close}
      size="md"
      mobilePresentation="page"
      morphFrom={opener}
      initialFocus="close"
      returnFocus={() => !navigated.current}
      focusFallback={() => opener}
      contentProps={{ "data-inbox-centre": "", "data-mobile-page": "" }}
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
function InboxContents({ accountId, onNavigate }: { accountId: string; onNavigate(): void }) {
  const items = useStore(inboxStore, (s) => s.document.items);
  const failed = useStore(inboxStore, (s) => s.saveFailed);
  const preferences = useStore(inboxPreferencesStore, (s) => s.preferences);
  const { locale, localeTag, preference } = useI18n();
  const text = inboxCopy(locale);
  const [recent, setRecent] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [now, setNow] = useState(Date.now);
  const navigate = useNavigate(),
    confirm = useConfirm();
  const password = useRootPassword(accountId);
  const scroll = useRef<HTMLDivElement>(null);
  const stableOrder = useRef<string[]>([]);
  const [scrolled, setScrolled] = useState(false);
  const pendingFocus = useRef<string | null>(null);
  const alive = useRef(true);
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 60_000);
    return () => window.clearInterval(timer);
  }, []);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  const ordered = useMemo(() => {
    const visible = items.filter((item) =>
      recent
        ? item.kind === "friendRequest" || item.kind === "friendAccepted"
        : inboxKindEnabled(item.kind, preferences),
    );
    // Snapshot priority once per open list; resolution never moves the row under a finger.
    const sorted = [...visible].sort(
      (a, b) => Number(actionableInbox(b)) - Number(actionableInbox(a)) || b.at - a.at,
    );
    const ids = sorted.map((item) => item.id);
    stableOrder.current = nextInboxOrder(stableOrder.current, ids);
    const index = new Map(visible.map((item) => [item.id, item]));
    const groups = ["today", "earlier", "older"] as const;
    return groups.flatMap((group) => {
      const rows = stableOrder.current
        .map((id) => index.get(id)!)
        .filter((item) => inboxTimeGroup(item.at, now) === group);
      return rows.length
        ? [
            { type: "heading" as const, id: group, text: text[group] },
            ...rows.map((item) => ({ type: "item" as const, id: item.id, item })),
          ]
        : [];
    });
  }, [items, preferences, recent, now, locale]);
  const virtual = useVirtualizer({
    count: ordered.length,
    getScrollElement: () => scroll.current,
    estimateSize: (index) => (ordered[index]?.type === "heading" ? 36 : 142),
    getItemKey: (index) => `${ordered[index].type}:${ordered[index].id}`,
    overscan: 5,
    // Preserve a reading anchor on prepend; at the top, show fresh news immediately.
    anchorTo: scrolled ? "end" : "start",
    followOnAppend: false,
  });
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
  function jump(item: InboxItem) {
    const source = item.source;
    let path = "/people";
    if (source.type === "channel") path = buildSpaceChannelRoute(source.space, source.channel);
    else if (source.type === "direct" || source.type === "invite" || source.type === "call")
      path = buildConversationRoute(source.peer);
    else if (source.type === "join") path = buildSpaceRoute(source.space);
    else if (source.type === "ownJoin")
      path = source.verdict === "approved" ? buildSpaceRoute(source.space) : "/spaces";
    else if (source.type === "status") path = source.route;
    onNavigate();
    acknowledgeInbox(item.id);
    inboxStore.setState({ open: false });
    void navigate(path, {
      state: {
        ...productLocationState(accountId),
        ...(source.type === "channel" ? { jumpToOperationId: source.message } : {}),
        ...((source.type === "direct" || source.type === "invite") && source.delivery
          ? { jumpToDeliveryId: source.delivery }
          : {}),
      },
    });
  }
  async function act(item: InboxItem, negative = false) {
    if (busy) return;
    const source = item.source;
    if (source.type === "buddy") {
      if (negative) recordInboxOutcome(item.id, "dismissed");
      else openBackupBuddy(source.peer, item.actor);
      return;
    }
    if (source.type === "call") {
      setBusy(item.id);
      try {
        await startDmCall(dmCallStore, source.peer);
      } catch {
        toast.show({ tone: "danger", title: text.failed });
      } finally {
        if (alive.current) setBusy(null);
      }
      return;
    }
    if (source.type === "status" && item.kind === "backupStale") {
      const secret = await password.request();
      if (secret === null) return;
      setBusy(item.id);
      try {
        const status = await backUpToBuddies(accountId, preference, secret);
        if (alive.current && backupBuddyStore.getState().accountId === accountId)
          applyBackupBuddyStatus(accountId, status);
      } catch {
        toast.show({ tone: "danger", title: text.failed });
      } finally {
        if (alive.current) setBusy(null);
      }
      return;
    }
    const result = await confirm({
      title: negative ? text.decline : source.type === "join" ? text.approve : text.accept,
      description: text.confirmRequest(item.actor || text.unknownActor, item.context),
      confirmLabel: negative ? text.decline : source.type === "join" ? text.approve : text.accept,
      tone: negative ? "danger" : "neutral",
      target: {
        key: item.id,
        isCurrent: () =>
          inboxStore.getState().accountId === accountId &&
          inboxStore
            .getState()
            .document.items.some((entry) => entry.id === item.id && !entry.outcome),
        invalidatedMessage: text.outcome("handled"),
      },
    });
    if (result.status !== "confirmed" || !alive.current) return;
    setBusy(item.id);
    try {
      if (source.type === "friend") {
        const snapshot = negative
          ? await ignoreContact(source.peer, source.requestId)
          : (await acceptContact(source.requestId)).snapshot;
        if (inboxStore.getState().accountId === accountId)
          canonicalStore.getState().acceptSnapshot(snapshot);
      } else if (source.type === "join") {
        await fetchScopedJoinRequests(scopedSpaceQueryStore, source.space);
        const fresh = scopedSpaceQueryStore.getState().entries[scopedJoinRequestsKey(source.space)];
        if (fresh?.kind !== "joinRequests" || fresh.status !== "ready")
          throw new Error("join_request_unavailable");
        if (
          !fresh.requests.some(
            (request) =>
              request.requesterAccountId === source.peer &&
              request.requestedAtMs === source.requestedAt,
          )
        ) {
          toast.show({ tone: "info", title: text.outcome("handled") });
          return;
        }
        if (negative) await scopedDenyJoinRequest(source.space, source.peer);
        else await scopedApproveJoinRequest(source.space, source.peer);
        recordInboxOutcome(item.id, negative ? "declined" : "accepted");
        await fetchScopedJoinRequests(scopedSpaceQueryStore, source.space);
        refreshScopedJoins();
      }
      toast.show({
        tone: "positive",
        title: negative
          ? text.outcome("declined")
          : source.type === "join"
            ? text.approved
            : text.outcome("accepted"),
      });
    } catch {
      toast.show({ tone: "danger", title: text.failed });
    } finally {
      if (alive.current) setBusy(null);
    }
  }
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
      {items.length > 0 && (
        <div className="inbox-toolbar">
          <div className="inbox-filter">
            <HubSelect
              label={text.title}
              labelVisibility="hidden"
              value={recent ? "recent" : "all"}
              placeholder={text.all}
              size="sm"
              options={[
                { value: "all", label: text.all, leading: <Filter size={16} /> },
                { value: "recent", label: text.recent, leading: <Users size={16} /> },
              ]}
              onValueChange={(value) => {
                stableOrder.current = [];
                setRecent(value === "recent");
                setScrolled(false);
                if (scroll.current) scroll.current.scrollTop = 0;
              }}
            />
          </div>
          <HubIconButton
            size="sm"
            label={text.markAll}
            icon={<CheckCheck size={18} />}
            disabled={
              !items.some((item) => inboxUnread(item) && inboxKindEnabled(item.kind, preferences))
            }
            onClick={() => acknowledgeInbox()}
          />
        </div>
      )}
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
        onScroll={() => setScrolled((scroll.current?.scrollTop ?? 0) > 0)}
      >
        {ordered.length === 0 ? (
          <p className="inbox-empty">{text.empty}</p>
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
                  ) : (
                    <InboxRow
                      item={entry.item}
                      index={row.index}
                      position={
                        ordered.slice(0, row.index).filter((entry) => entry.type === "item")
                          .length + 1
                      }
                      total={ordered.filter((entry) => entry.type === "item").length}
                      now={now}
                      localeTag={localeTag}
                      busy={busy === entry.item.id}
                      disabled={busy !== null}
                      onOpen={() => jump(entry.item)}
                      onAction={(negative) => void act(entry.item, negative)}
                    />
                  )}
                </div>
              );
            })}
          </div>
        )}
      </div>
      {password.prompt}
    </div>
  );
}
function InboxRow({
  item,
  index,
  position,
  total,
  now,
  localeTag,
  busy,
  disabled,
  onOpen,
  onAction,
}: {
  item: InboxItem;
  index: number;
  position: number;
  total: number;
  now: number;
  localeTag: string;
  busy: boolean;
  disabled: boolean;
  onOpen(): void;
  onAction(negative?: boolean): void;
}) {
  const { locale } = useI18n(),
    text = inboxCopy(locale);
  const definition = inboxDefinition(item.kind);
  const title = inboxTitle(item.kind, locale, item.actor || text.unknownActor, item.count);
  const showContent = useStore(
    notificationPreferencesStore,
    (state) => state.preferences.showContent,
  );
  const owner = useStore(inboxStore, (state) => state.accountId);
  const liveExcerpt = useStore(conversationStore, (state) => {
    if (!showContent || item.source.type !== "direct" || !owner) return "";
    const source = item.source;
    const entry = state.entries[conversationKey(owner, source.peer)];
    return (
      entry?.messages.find(
        (message) =>
          message.deliveryId === source.delivery || message.archiveSeq === source.sequence,
      )?.text ?? ""
    );
  });
  const context = liveExcerpt || item.context || registeredInboxContext(item.kind, locale);
  const source = item.source;
  const peer = "peer" in source ? source.peer : null;
  const Icon =
    definition.category === "security" || definition.category === "backup"
      ? ShieldCheck
      : definition.category === "files"
        ? Download
        : definition.category === "friends"
          ? Users
          : definition.category === "spaces"
            ? Boxes
            : definition.category === "calls"
              ? Phone
              : definition.category === "app"
                ? Bell
                : MessageCircle;
  const minutes = Math.max(0, Math.floor((now - item.at) / 60_000));
  const time =
    minutes === 0
      ? text.now
      : new Intl.RelativeTimeFormat(localeTag, { numeric: "auto", style: "short" }).format(
          minutes < 60
            ? -minutes
            : minutes < 1440
              ? -Math.floor(minutes / 60)
              : -Math.floor(minutes / 1440),
          minutes < 60 ? "minute" : minutes < 1440 ? "hour" : "day",
        );
  const action = !item.outcome ? definition.action : undefined;
  const primary =
    action === "friend"
      ? text.accept
      : action === "join"
        ? text.approve
        : action === "buddy"
          ? text.add
          : action === "call"
            ? text.call
            : text.recheck;
  return (
    <article
      tabIndex={0}
      data-inbox-index={index}
      data-inbox-item={item.id}
      className="inbox-row"
      data-action-kind={definition.action}
      data-unread={inboxUnread(item) ? "" : undefined}
      aria-posinset={position}
      aria-setsize={total}
      aria-label={`${title}${inboxUnread(item) ? `. ${text.unread}` : ""}`}
      onKeyDown={(event) => {
        if (event.key === "Enter" && event.target === event.currentTarget) {
          event.preventDefault();
          onOpen();
        }
      }}
    >
      <span className="inbox-row-avatar">
        {peer ? (
          <HubAvatar
            seed={peer}
            name={item.actor || text.unknownActor}
            size="lg"
            standalone={false}
          />
        ) : (
          <Icon size={28} aria-hidden="true" />
        )}
      </span>
      <HubTooltip content={title}>
        <HubButton
          variant="quiet"
          size="sm"
          className="inbox-item-button"
          aria-label={title}
          aria-describedby={`${context ? `inbox-context-${index} ` : ""}inbox-meta-${index}`}
          style={{ blockSize: "auto", padding: 0 }}
          onClick={onOpen}
        >
          <span className="inbox-row-copy" data-user-text="">
            <strong className="inbox-title">{title}</strong>
            {context && (
              <span
                id={`inbox-context-${index}`}
                className="inbox-context"
                data-user-text={item.context ? "" : undefined}
                dir="auto"
              >
                {context}
              </span>
            )}
            {item.outcome ? (
              <span id={`inbox-meta-${index}`} className="inbox-outcome">
                {text.outcome(item.outcome)}
              </span>
            ) : (
              <time id={`inbox-meta-${index}`} dateTime={new Date(item.at).toISOString()}>
                {time}
              </time>
            )}
          </span>
        </HubButton>
      </HubTooltip>
      <div className="inbox-row-actions">
        {action ? (
          <>
            <HubButton
              size="sm"
              variant="primary"
              aria-label={`${primary}: ${item.actor || item.context || title}`}
              busy={busy}
              disabled={disabled}
              onClick={() => onAction()}
            >
              {primary}
            </HubButton>
            {(action === "friend" || action === "join" || action === "buddy") && (
              <HubButton
                size="sm"
                variant="quiet"
                aria-label={`${action === "buddy" ? text.later : text.decline}: ${item.actor || text.unknownActor}`}
                disabled={disabled}
                onClick={() => onAction(true)}
              >
                {action === "buddy" ? text.later : text.decline}
              </HubButton>
            )}
          </>
        ) : inboxUnread(item) ? (
          <HubIconButton
            size="sm"
            label={`${text.read}: ${title}`}
            icon={<CheckCheck size={16} />}
            onClick={() => acknowledgeInbox(item.id)}
          />
        ) : null}
      </div>
    </article>
  );
}
