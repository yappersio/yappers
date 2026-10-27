import {
  Bell,
  Boxes,
  CheckCheck,
  Download,
  MessageCircle,
  Phone,
  ShieldCheck,
  Users,
} from "lucide-react";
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
            : text.recheck;
  return (
    <article
      tabIndex={0}
      data-inbox-index={index}
      data-inbox-item={item.id}
      data-inbox-kind={item.kind}
      data-inbox-outcome={item.outcome ?? "pending"}
      data-inbox-acknowledged={item.acknowledgedAt === null ? "false" : "true"}
      data-inbox-peer={peer ?? undefined}
      data-inbox-space={"space" in source ? source.space ?? undefined : undefined}
      data-inbox-channel={source.type === "channel" ? source.channel : undefined}
      data-inbox-message={source.type === "channel" ? source.message : undefined}
      data-inbox-event-count={item.count}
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
              data-inbox-action="primary"
              disabled={disabled}
              onClick={() => onAction()}
            >
              {primary}
            </HubButton>
            {(action === "friend" || action === "join" || action === "buddy") && (
              <HubButton
                size="sm"
                variant="quiet"
                aria-label={`${secondary}: ${item.actor || text.unknownActor}`}
                disabled={disabled}
                data-inbox-action="secondary"
                onClick={() => onAction(true)}
              >
                {secondary}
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
