import {
  Bell,
  Boxes,
  CheckCheck,
  Download,
  MessageCircle,
  MoreHorizontal,
  Phone,
  ShieldCheck,
  Users,
} from "lucide-react";
import { useState } from "react";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { useKnownMemberNames } from "../../features/people/personName";
import { scopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { HubMenu } from "../../shared/ui/primitive/HubMenu";
import { inboxActorName, inboxActorPeer, inboxContactName } from "./inboxActor";
import { useStore } from "zustand";
import { useI18n } from "../../i18n/I18nProvider";
import { conversationStore, conversationKey } from "../../features/messages/conversationStore";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { notificationPreferencesStore } from "./notificationPreferences";
import { acknowledgeInbox, inboxStore } from "./inboxStore";
import { inboxUnread, type InboxItem } from "./inboxModel";
import { inboxDefinition, registeredInboxContext } from "./inboxRegistry";
import { inboxCopy, inboxTitle } from "./inboxCopy";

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
  const action = definition.action ?? (item.kind === "spaceInvite" ? "invite" : undefined);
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
  return (
    <article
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
      data-action-kind={action}
      data-unread={unread ? "" : undefined}
      aria-posinset={position}
      aria-setsize={total}
      aria-label={`${title}${unread ? `. ${text.unread}` : ""}`}
      aria-describedby={`${context ? `inbox-context-${index} ` : ""}inbox-meta-${index}`}
      onClick={(event) => {
        // Portaled menu clicks still bubble through their React ancestors.
        if ((event.target as HTMLElement).closest("button, [role=menu], [role=menuitem]")) return;
        onOpen();
      }}
      onKeyDown={(event) => {
        if (event.key === "Enter" && event.target === event.currentTarget) {
          event.preventDefault();
          onOpen();
        }
      }}
    >
      <span className="inbox-row-avatar" data-actor={peer ? "" : undefined} aria-hidden="true">
        {peer ? (
          <HubAvatar seed={peer} name={actor} size="compact" standalone={false} />
        ) : (
          <Icon size={18} aria-hidden="true" />
        )}
      </span>
      <div className="inbox-row-copy">
        <div className="inbox-row-heading">
          <HubTooltip kind="truncation" content={title}>
            <span className="inbox-title" data-truncate="" data-user-text="">
              {actorAt < 0 ? title : <>{title.slice(0, actorAt)}<strong>{actor}</strong>{title.slice(actorAt + actor.length)}</>}
            </span>
          </HubTooltip>
          <time id={`inbox-meta-${index}`} dateTime={new Date(item.at).toISOString()}>{time}</time>
        </div>
        {context && (
          <HubTooltip kind="truncation" content={context}>
            <span id={`inbox-context-${index}`} className="inbox-context" data-truncate="" data-user-text="" dir="auto">{context}</span>
          </HubTooltip>
        )}
        {action ? (
          <div className="inbox-row-actions" onClick={(event) => event.stopPropagation()}>
            <HubButton
              size="sm"
              variant="primary"
              data-inbox-action="primary"
              aria-label={`${primary}: ${actorAt >= 0 ? actor : title}`}
              state={item.outcome ? "done" : busy && !negativeBusy ? "busy" : "idle"}
              doneLabel={item.outcome ? text.outcome(item.outcome) : undefined}
              disabled={disabled || !!item.outcome}
              onClick={() => { setNegativeBusy(false); if (action === "invite") onOpen(); else onAction(); }}
            >{primary}</HubButton>
            {(action === "friend" || action === "join" || action === "buddy") && (
              <HubButton
                size="sm"
                variant="quiet"
                data-inbox-action="secondary"
                aria-label={`${secondary}: ${actor}`}
                busy={busy && negativeBusy}
                disabled={disabled || !!item.outcome}
                onClick={() => { setNegativeBusy(true); onAction(true); }}
              >{secondary}</HubButton>
            )}
          </div>
        ) : item.outcome && item.outcome !== "read" ? (
          <span className="inbox-outcome">{text.outcome(item.outcome)}</span>
        ) : null}
      </div>
      <span className="inbox-unread-dot" aria-hidden="true" />
      <div className="inbox-row-tools" onClick={(event) => event.stopPropagation()}>
        {unread && (
          <HubIconButton size="sm" label={text.read} icon={<CheckCheck size={16} />}
            data-inbox-action="read" onClick={() => acknowledgeInbox(item.id)} />
        )}
        <HubMenu label={text.more}
          trigger={{ kind: "custom", render: (props) => <button {...props} className="hub-icon-button hub-scope-icon-button hub-part-root" data-scope="icon-button" data-part="root" data-size="sm" aria-label={text.more} data-inbox-action="more"><MoreHorizontal size={16} aria-hidden="true" /></button> }}
          items={[
            { id: "open", label: text.open, onSelect: onOpen },
            ...(unread ? [{ id: "read", label: text.read, onSelect: () => acknowledgeInbox(item.id) }] : []),
          ]}
        />
      </div>
    </article>
  );
}
