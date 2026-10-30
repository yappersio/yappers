import {
  ArrowRight, Bell, Boxes, Check, Download, Mail, MailOpen,
  MessageCircle, Phone, ShieldCheck, Trash2, UserRound, Users, Video, X,
} from "lucide-react";
import { Fragment, useRef, useState } from "react";
import { useI18n } from "../../i18n/I18nProvider";
import { useCamera } from "../../features/calls/cameraHooks";
import { HubContextMenu } from "../../shared/ui/primitive/HubMenu";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { acknowledgeInbox, markInboxUnread, removeInboxItem } from "./inboxStore";
import { inboxUnread, type InboxItem } from "./inboxModel";
import { inboxDefinition, inboxTitleParts, type InboxCategory } from "./inboxRegistry";
import { inboxCopy } from "./inboxCopy";
import type { ResolvedInboxActor } from "./inboxActor";
import {
  callBackVideo, inboxMetaLine, inboxRelativeTime, inboxRemovalNeighbour, inboxRowActions,
  type InboxActionIcon, type InboxActionPresentation,
} from "./inboxRowPresentation";
import { InboxTitle } from "./InboxTitle";

const actionIcons: Record<InboxActionIcon, typeof Check> = {
  check: Check, close: X, phone: Phone, video: Video, shield: ShieldCheck, arrow: ArrowRight,
};
const categoryIcons: Record<InboxCategory, typeof Bell> = {
  security: ShieldCheck, backup: ShieldCheck, files: Download, friends: Users,
  spaces: Boxes, calls: Phone, app: Bell, messages: MessageCircle,
};

export function InboxRow({
  item, actor, context, index, position, total, now, localeTag,
  busy, disabled, onOpen, onAction,
}: {
  item: InboxItem;
  actor: ResolvedInboxActor;
  context: string;
  index: number;
  position: number;
  total: number;
  now: number;
  localeTag: string;
  busy: boolean;
  disabled: boolean;
  onOpen(): void;
  onAction(actor: string, negative?: boolean): void;
}) {
  const { locale } = useI18n();
  const text = inboxCopy(locale);
  const missedVideo = item.source.type === "call" && item.source.video;
  const parts = inboxTitleParts(item.kind, locale, actor.name, item.count, missedVideo);
  const unread = inboxUnread(item);
  const [negativeBusy, setNegativeBusy] = useState(false);
  const rowRef = useRef<HTMLElement>(null);
  const source = item.source;
  const showAvatar = actor.peer !== undefined && !actor.unknown;
  const Icon = actor.unknown ? UserRound : categoryIcons[inboxDefinition(item.kind).category];
  const cameraAvailable = useCamera().available;
  const actions = inboxRowActions(item.kind, item.outcome, locale,
    callBackVideo(missedVideo, cameraAvailable));
  const time = inboxRelativeTime(item.at, now, locale, localeTag);
  const meta = inboxMetaLine(context, item.outcome, time, locale);
  const dateTime = new Date(item.at).toISOString();

  function fallbackFocus() {
    return rowRef.current
      ?? document.querySelector<HTMLElement>("[data-inbox-item]")
      // The last row gone, focus stays in the open dialog rather than behind it.
      ?? document.querySelector<HTMLElement>("[data-inbox-centre] button");
  }
  function remove() {
    const row = rowRef.current;
    if (!row) return;
    const feed = row.closest('[role="feed"]');
    const rows = [...(feed?.querySelectorAll<HTMLElement>("[data-inbox-item]") ?? [])];
    const neighbour = inboxRemovalNeighbour(rows, rows.indexOf(row));
    removeInboxItem(item.id);
    requestAnimationFrame(() => {
      (neighbour?.isConnected ? neighbour : fallbackFocus())?.focus();
    });
  }
  function toggleRead() {
    if (unread) acknowledgeInbox(item.id);
    else markInboxUnread(item.id);
  }
  function actionButton(button: InboxActionPresentation, negative = false) {
    const ActionIcon = actionIcons[button.icon];
    const pending = busy && (negative === negativeBusy);
    const subject = parts.actor ? actor.name : parts.text;
    function activate() {
      setNegativeBusy(negative);
      if (actions.action === "invite") onOpen();
      else onAction(actor.name, negative);
    }
    return (
      <HubIconButton
        className={negative ? undefined : "inbox-action-primary"}
        size="sm"
        label={`${button.label}: ${subject}`}
        data-inbox-action={negative ? "secondary" : "primary"}
        aria-busy={pending || undefined}
        disabled={disabled || busy}
        icon={pending ? <HubSpinner size={16} /> : <ActionIcon size={16} aria-hidden="true" />}
        onClick={activate}
      />
    );
  }
  return (
    <HubContextMenu
      label={parts.text}
      disabled={busy}
      focusFallback={fallbackFocus}
      items={[
        { id: "open", label: text.open, icon: <ArrowRight size={16} />, onSelect: onOpen },
        {
          id: "read", label: unread ? text.read : text.markUnread,
          icon: unread ? <MailOpen size={16} /> : <Mail size={16} />,
          onSelect: toggleRead,
        },
        { id: "remove", label: text.remove, icon: <Trash2 size={16} />, onSelect: remove },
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
          data-inbox-peer={actor.peer}
          data-inbox-space={"space" in source ? source.space ?? undefined : undefined}
          data-inbox-channel={"channel" in source ? source.channel : undefined}
          data-inbox-message={"message" in source ? source.message : undefined}
          data-inbox-event-count={item.count}
          className="inbox-row"
          data-action-kind={actions.action}
          data-unread={unread ? "" : undefined}
          aria-posinset={position}
          aria-setsize={total}
          aria-label={`${parts.text}${unread ? `. ${text.unread}` : ""}`}
          aria-describedby={`inbox-meta-${index}`}
          onClick={(event) => {
            // Long-press and portaled menu presses must not also open the row.
            if (event.defaultPrevented || menuProps["aria-expanded"]) return;
            if (!event.currentTarget.contains(event.target as Node)) return;
            onOpen();
          }}
          onPointerDown={(event) => {
            if (!(event.target as Element).closest("button")) menuProps.onPointerDown?.(event);
          }}
          onKeyDown={(event) => {
            menuProps.onKeyDown?.(event);
            if (event.defaultPrevented || event.target !== event.currentTarget) return;
            if (event.key === "Enter") {
              event.preventDefault();
              onOpen();
            }
          }}
        >
          <span className="inbox-unread-dot" aria-hidden="true" />
          <span className="inbox-row-avatar" data-actor={showAvatar ? "" : undefined}>
            {showAvatar ? (
              <HubAvatar seed={actor.peer} name={actor.name} size="lg" standalone={false} />
            ) : <Icon size={18} aria-hidden="true" />}
          </span>
          <div className="inbox-row-copy">
            <InboxTitle parts={parts} />
            <div id={`inbox-meta-${index}`} className="inbox-meta">
              {meta.map((part, partIndex) => (
                <Fragment key={part.kind}>
                  {partIndex > 0 && (
                    <span className="inbox-meta-divider" aria-hidden="true">·</span>
                  )}
                  {part.kind === "time" ? <time dateTime={dateTime}>{part.text}</time> : (
                    <HubTooltip kind="truncation" content={part.text}>
                      <span
                        className={part.kind === "context" ? "inbox-context" : "inbox-outcome"}
                        data-truncate=""
                        data-user-text={part.kind === "context" ? "" : undefined}
                        dir="auto"
                      >{part.text}</span>
                    </HubTooltip>
                  )}
                </Fragment>
              ))}
            </div>
          </div>
          {actions.primary && (
            <div className="inbox-row-actions" onClick={(event) => event.stopPropagation()}>
              {actionButton(actions.primary)}
              {actions.secondary && actionButton(actions.secondary, true)}
            </div>
          )}
        </article>
      )}
    />
  );
}
