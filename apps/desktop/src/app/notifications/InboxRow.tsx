import {
  Bell,
  Boxes,
  Check,
  X,
  ArrowRight,
  Trash2,
  MailOpen,
  Mail,
  Download,
  MessageCircle,
  Phone,
  ShieldCheck,
  Users,
} from "lucide-react";
import { useRef, useState } from "react";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { useKnownMemberNames } from "../../features/people/personName";
import { scopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { HubContextMenu } from "../../shared/ui/primitive/HubMenu";
import { inboxActorName, inboxActorPeer, inboxContactName } from "./inboxActor";
import { useStore } from "zustand";
import { useI18n } from "../../i18n/I18nProvider";
import { conversationStore, conversationKey } from "../../features/messages/conversationStore";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { notificationPreferencesStore } from "./notificationPreferences";
import { acknowledgeInbox, inboxStore, markInboxUnread, removeInboxItem } from "./inboxStore";
import { inboxUnread, type InboxItem } from "./inboxModel";
import { inboxDefinition, registeredInboxContext } from "./inboxRegistry";
import { inboxCopy, inboxTitle } from "./inboxCopy";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { InboxTitle } from "./InboxTitle";

export function InboxRow({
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
  const owner = useStore(inboxStore, (state) => state.accountId);
  const members = useKnownMemberNames();
  const channelPeer = useStore(scopedSpaceQueryStore, (state) => {
    if (state.accountId !== owner || item.source.type !== "channel") return undefined;
    const source = item.source;
    for (const entry of Object.values(state.entries)) {
      if (entry.kind !== "messages" || entry.spaceId !== source.space || entry.channelId !== source.channel) continue;
      const message = entry.messages.find((message) => message.createOperationId === source.message);
      if (message) return message.authorAccountId;
    }
    return undefined;
  });
  const peer = inboxActorPeer(item) ?? channelPeer;
  const contactName = useStore(canonicalStore, (state) => {
    const account = state.loadState.kind === "ready" ? state.loadState.snapshot.account : null;
    if (account?.state !== "ready" || account.accountId !== owner) return "";
    const contact = account.contacts.find((contact) => contact.accountId === peer);
    return contact ? inboxContactName(contact, members) : "";
  });
  const actor = contactName || inboxActorName(peer ? members.get(peer) : "") || inboxActorName(item.actor) || text.unknownActor;
  const title = inboxTitle(item.kind, locale, actor, item.count);
  const actorAt = title.indexOf(actor);
  const unread = inboxUnread(item);
  const [negativeBusy, setNegativeBusy] = useState(false);
  const rowRef = useRef<HTMLElement>(null);
  const showContent = useStore(
    notificationPreferencesStore,
    (state) => state.preferences.showContent,
  );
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
  const channelContext = useStore(scopedSpaceQueryStore, (state) => {
    if (state.accountId !== owner || item.source.type !== "channel") return "";
    const source = item.source;
    const entries = Object.values(state.entries);
    const list = entries.find((entry) => entry.kind === "spaceList");
    const channels = entries.find((entry) => entry.kind === "channels" && entry.spaceId === source.space);
    const space = list?.kind === "spaceList" ? list.spaces.find((space) => space.spaceId === source.space)?.name : "";
    const channel = channels?.kind === "channels" ? channels.channels.find((channel) => channel.channelId === source.channel)?.name : "";
    return channel ? [space, `#${channel}`].filter(Boolean).join(" \u00b7 ") : "";
  });
  const context = liveExcerpt || channelContext || item.context || registeredInboxContext(item.kind, locale);
  const source = item.source;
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
  const action = item.outcome ? undefined : definition.action ?? (item.kind === "spaceInvite" ? "invite" : undefined);
  const secondary = action === "buddy" ? text.later : text.decline;
  const primary =
    action === "friend"
      ? text.accept
      : action === "join"
        ? text.approve
        : action === "buddy"
          ? text.add
          : action === "call"
            ? text.call
            : action === "invite"
              ? text.open
              : text.recheck;
  const PrimaryIcon = action === "call" ? Phone : action === "recheck" ? ShieldCheck : action === "invite" ? ArrowRight : Check;
  const metaContext = context || (item.outcome && item.outcome !== "read" ? text.outcome(item.outcome) : "");
  function fallbackFocus() {
    return rowRef.current ?? document.querySelector<HTMLElement>("[data-inbox-item]") ?? document.querySelector<HTMLElement>("[data-inbox-bell]");
  }
  return (
    <HubContextMenu
      label={title}
      disabled={busy}
      focusFallback={fallbackFocus}
      items={[
        { id: "open", label: text.open, icon: <ArrowRight size={16} />, onSelect: onOpen },
        { id: "read", label: unread ? text.read : text.markUnread, icon: unread ? <MailOpen size={16} /> : <Mail size={16} />,
          onSelect: () => { if (unread) acknowledgeInbox(item.id); else markInboxUnread(item.id); } },
        { id: "remove", label: text.remove, icon: <Trash2 size={16} />, onSelect: () => {
          const next = [...(rowRef.current?.closest('[role="feed"]')?.querySelectorAll<HTMLElement>("[data-inbox-item]") ?? [])]
            .find((row) => row !== rowRef.current);
          removeInboxItem(item.id);
          requestAnimationFrame(() => (next?.isConnected ? next : fallbackFocus())?.focus());
        } },
      ]}
      renderTarget={(menuProps) => (
        <article
          {...menuProps}
          ref={rowRef}
          tabIndex={0}
          data-inbox-index={index}
          data-inbox-item={item.id}
          data-inbox-kind={item.kind}
          data-inbox-outcome={item.outcome ?? "pending"}
          data-inbox-acknowledged={item.acknowledgedAt === null ? "false" : "true"}
          data-inbox-peer={peer}
          data-inbox-space={"space" in source ? source.space ?? undefined : undefined}
          data-inbox-channel={"channel" in source ? source.channel : undefined}
          data-inbox-message={"message" in source ? source.message : undefined}
          data-inbox-event-count={item.count}
          className="inbox-row"
          data-action-kind={definition.action ?? (item.kind === "spaceInvite" ? "invite" : undefined)}
          data-unread={unread ? "" : undefined}
          aria-posinset={position}
          aria-setsize={total}
          aria-label={`${title}${unread ? `. ${text.unread}` : ""}`}
          aria-describedby={`inbox-meta-${index}`}
          onClick={(event) => {
            if (event.defaultPrevented || menuProps["aria-expanded"] ||
                !event.currentTarget.contains(event.target as Node) ||
                (event.target as Element).closest("button")) return;
            onOpen();
          }}
          onPointerDown={(event) => {
            if (!(event.target as Element).closest("button")) menuProps.onPointerDown?.(event);
          }}
          onKeyDown={(event) => {
            menuProps.onKeyDown?.(event);
            if (!event.defaultPrevented && event.key === "Enter" && event.target === event.currentTarget) {
              event.preventDefault();
              onOpen();
            }
          }}
        >
          <span className="inbox-unread-dot" aria-hidden="true" />
          <span className="inbox-row-avatar" data-actor={peer ? "" : undefined} aria-hidden="true">
            {peer ? <HubAvatar seed={peer} name={actor} size="lg" standalone={false} /> : <Icon size={18} aria-hidden="true" />}
          </span>
          <div className="inbox-row-copy">
            <InboxTitle title={title} actor={actor} unread={unread} />
            <div id={`inbox-meta-${index}`} className="inbox-meta">
              {metaContext && <>
                <HubTooltip kind="truncation" content={metaContext}>
                  <span className="inbox-context" data-truncate="" data-user-text="" dir="auto">{metaContext}</span>
                </HubTooltip>
                <span className="inbox-meta-divider" aria-hidden="true">·</span>
              </>}
              <time dateTime={new Date(item.at).toISOString()}>{time}</time>
            </div>
          </div>
          {action && (
            <div className="inbox-row-actions" onClick={(event) => event.stopPropagation()}>
              <HubIconButton
                className="inbox-action-primary"
                size="sm"
                label={`${primary}: ${actorAt >= 0 ? actor : title}`}
                data-inbox-action="primary"
                aria-busy={busy && !negativeBusy || undefined}
                disabled={disabled || busy}
                icon={busy && !negativeBusy ? <HubSpinner size={16} /> : <PrimaryIcon size={16} aria-hidden="true" />}
                onClick={() => { setNegativeBusy(false); if (action === "invite") onOpen(); else onAction(); }}
              />
              {(action === "friend" || action === "join" || action === "buddy") && (
                <HubIconButton
                  size="sm"
                  label={`${secondary}: ${actor}`}
                  data-inbox-action="secondary"
                  aria-busy={busy && negativeBusy || undefined}
                  disabled={disabled || busy}
                  icon={busy && negativeBusy ? <HubSpinner size={16} /> : <X size={16} aria-hidden="true" />}
                  onClick={() => { setNegativeBusy(true); onAction(true); }}
                />
              )}
            </div>
          )}
        </article>
      )}
    />
  );
}
