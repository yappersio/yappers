import { useMobileMessagePress } from "../../../mobile/useMobileMessagePress";
import { MobileChatRow } from "../../../mobile/MobileChatMessages";
import { isMobileRuntime } from "../../platform/mobileRuntime";
import { anatomyProps } from "../anatomy";
// Message row (design-system 6.47): one message inside a group. The body is
// selectable text with preserved line breaks, each paragraph in its own
// direction; the owner may draw it as markup, links and mentions (`body`),
// and puts cards under it (`embeds`) and the line a reply quotes above it
// (`reply`). Placeholder kinds say why there is no text. The hover and focus toolbar is
// an overlay at the row's top-end corner and takes no space; it mounts with the row's first
// pointer or focus and then stays, so a timeline renders none of its rows' buttons and pickers
// up front; the gutter (the
// group's avatar column) shows a continuation row's time on hover and the
// meta column holds the delivery tick, both in fixed boxes, so no state
// change moves the text. With `metaPlacement="inline"` the tick instead
// follows the text (after the edited marker), as some concepts draw it. Own-message actions live only in the toolbar
// and the context menu, both supplied by the owner. A marker line above the
// body (a pinned message) and a reaction bar under it are the owner's too.
//
// Accessible name and description, after the article pattern of the APG
// feed: an article does not take its name from its content, so each row is
// named by its author and time ("Ada 14:05", through the enclosing group's
// ids and the row's own time) and described by its content and delivery
// tick, which also stay readable inside the article.

import { History } from "lucide-react";
import { useContext, useId, useState, type FocusEvent, type HTMLAttributes, type PointerEvent, type ReactNode } from "react";

import { MessageGroupContext } from "./HubMessageGroup";

/** What the row shows (the Spaces content kinds; direct messages use `available`). */
export type MessageRowContent =
  | {
      kind: "available";
      /** The plain text; the row has a body only while this is not empty. */
      text: string | null;
      /**
       * The text as the message shows it (markup, links, mentions), given what follows its last
       * line (the edited marker, the inline tick). Without it the plain text shows as it is.
       */
      body?: (trailing: ReactNode) => ReactNode;
      /** Cards under the text: a Space invitation, a link's preview. */
      embeds?: ReactNode;
      attachments?: ReactNode;
      emptyLabel?: string;
    }
  | { kind: "keyPending"; label: string }
  | { kind: "contentPending"; label: string }
  | { kind: "deleted"; label: string }
  | { kind: "malformed"; label: string };

export interface HubMessageRowProps extends Omit<HTMLAttributes<HTMLElement>, "content" | "title"> {
  /** The message's stable key: `data-key`, used by the timeline's anchoring and jumps. */
  messageKey: string;
  content: MessageRowContent;
  /** The edited marker, optionally with its timestamp tooltip; absent while unedited. */
  edited?: ReactNode;
  own: boolean;
  /** A `HubDeliveryTick`, or nothing. */
  tick?: ReactNode;
  /** Where the tick sits: its own column at the row's end (default), or inline after the text. */
  metaPlacement?: "end" | "inline";
  /** A `HubToolbar` of message actions, shown on hover and focus. */
  toolbar?: ReactNode;
  /** A layer the toolbar opened (a picker) is open: the toolbar stays shown. */
  actionsOpen?: boolean;
  /** A line above the body stating the message's standing ("Pinned"). */
  marker?: ReactNode;
  /** The line a reply quotes of the message it answers, above the body. */
  reply?: ReactNode;
  /** The reaction bar under the body and attachments. */
  reactions?: ReactNode;
  /** The message is being edited in the composer (a static ring). */
  editing?: boolean;
  /** A jump-to-message highlight (2 s, owned by the timeline). */
  highlighted?: boolean;
  /** The message mentions the reader or answers one of theirs: the look's mention tint. */
  mentioned?: boolean;
  /** The time shown in the gutter on hover of a continuation row. */
  time?: { label: string; dateTime: string };
}

export function HubMessageRow({
  messageKey,
  content,
  edited,
  own,
  tick,
  metaPlacement = "end",
  toolbar,
  actionsOpen = false,
  marker,
  reply,
  reactions,
  editing = false,
  highlighted = false,
  mentioned = false,
  time,
  ...articleProps
}: HubMessageRowProps) {
  const mobilePress = useMobileMessagePress(articleProps.onContextMenu !== undefined);
  const group = useContext(MessageGroupContext);
  // A static render (server markup, no document) has no pointer to wait for: it draws the toolbar.
  const [toolbarArmed, setToolbarArmed] = useState(() => typeof document === "undefined");
  const showToolbar = toolbar !== undefined && (toolbarArmed || actionsOpen);

  const timeId = useId();
  const mainId = useId();
  const metaId = useId();
  const nameIds = [group?.authorId, time !== undefined ? timeId : group?.timeId].filter(
    (id): id is string => id !== undefined,
  );
  const inlineMeta =
    (metaPlacement === "inline" || isMobileRuntime()) && tick !== undefined && tick !== null ? (
      <span id={metaId} data-scope="message-row" data-part="meta" data-placement="inline" className="hub-has-scope hub-scope-message-row hub-has-part hub-part-meta">
        {isMobileRuntime() && time && <time className="mobile-inline-message-time" dateTime={time.dateTime}>{time.label}</time>}
        {tick}
      </span>
    ) : null;
  if (isMobileRuntime()) return <MobileChatRow {...mobilePress} {...articleProps} tabIndex={0} time={time} timeId={timeId}
    aria-labelledby={nameIds.length > 0 ? nameIds.join(" ") : undefined}
    aria-describedby={tick === undefined || tick === null ? mainId : `${mainId} ${metaId}`}
    data-scope="message-row" data-part="row" data-key={messageKey} data-kind={content.kind}
    data-own={own || undefined} data-editing={editing || undefined} data-highlighted={highlighted || undefined}
    data-actions-open={actionsOpen || undefined} data-mentioned={mentioned || undefined}>
    <div id={mainId}>
      {marker && <p data-type="caption">{marker}</p>}{reply}
      <MessageRowBody content={content} edited={edited} inlineMeta={inlineMeta} />{reactions}
    </div>
  </MobileChatRow>;
  return (
    <article
      {...mobilePress}

      tabIndex={0}
      aria-labelledby={nameIds.length > 0 ? nameIds.join(" ") : undefined}
      aria-describedby={tick === undefined || tick === null ? mainId : `${mainId} ${metaId}`}
      {...anatomyProps("article", {
...(articleProps),
"data-scope": "message-row",
"data-part": "row",
"data-key": messageKey,
"data-kind": content.kind,
"data-own": own ? "" : undefined,
"data-editing": editing ? "" : undefined,
"data-highlighted": highlighted ? "" : undefined,
"data-mentioned": mentioned ? "" : undefined,
"data-meta": metaPlacement === "inline" ? "inline" : undefined,
"data-actions-open": actionsOpen ? "" : undefined,
"onPointerEnter": (event: PointerEvent<HTMLElement>) => {
        articleProps.onPointerEnter?.(event);
        setToolbarArmed(true);
      },
"onFocus": (event: FocusEvent<HTMLElement>) => {
        articleProps.onFocus?.(event);
        setToolbarArmed(true);
      }
})}
    >
      <div data-scope="message-row" data-part="gutter" className="hub-has-scope hub-scope-message-row hub-has-part hub-part-gutter">
        {time !== undefined && (
          <time id={timeId} data-scope="message-row" data-part="time" data-type="meta" dateTime={time.dateTime} className="hub-has-scope hub-scope-message-row hub-has-part hub-part-time">
            {time.label}
          </time>
        )}
      </div>
      <div id={mainId} data-scope="message-row" data-part="main" className="hub-has-scope hub-scope-message-row hub-has-part hub-part-main">
        {marker !== undefined && (
          <p data-scope="message-row" data-part="marker" data-type="meta" className="hub-has-scope hub-scope-message-row hub-has-part hub-part-marker">
            {marker}
          </p>
        )}
        {reply}
        <MessageRowBody content={content} edited={edited} inlineMeta={inlineMeta} />
        {reactions}
      </div>
      {metaPlacement === "end" && (
        <div id={metaId} data-scope="message-row" data-part="meta" className="hub-has-scope hub-scope-message-row hub-has-part hub-part-meta">
          {tick}
        </div>
      )}
      {!isMobileRuntime() && showToolbar && (
        <div data-scope="message-row" data-part="toolbar" className="hub-has-scope hub-scope-message-row hub-has-part hub-part-toolbar">
          {toolbar}
        </div>
      )}
    </article>
  );
}

function MessageRowBody({
  content,
  edited,
  inlineMeta,
}: {
  content: MessageRowContent;
  edited: ReactNode;
  /** The inline tick, after the text (or after the attachments without text). */
  inlineMeta: ReactNode;
}) {
  const editedMarker =
    edited === undefined ? null : (
      // UI text inside a user-text paragraph: isolated, so it never sets or joins the text's direction.
      <bdi data-scope="message-row" data-part="edited" data-type="meta" className="hub-has-scope hub-scope-message-row hub-has-part hub-part-edited">
        {edited}
      </bdi>
    );
  switch (content.kind) {
    case "available": {
      const hasText = content.text !== null && content.text.length > 0;
      const attachmentMeta = !hasText && content.attachments !== undefined && inlineMeta !== null;
      // What follows the last line of text, on that line. A real space before each part, so the
      // text and the marker never run together when read out.
      const trailing =
        editedMarker === null && inlineMeta === null ? null : (
          <>
            {editedMarker === null ? null : " "}
            {editedMarker}
            {inlineMeta === null ? null : " "}
            {inlineMeta}
          </>
        );
      return (
        <>
          {hasText && (
            <div data-scope="message-row" data-part="body" data-type="body" data-selectable="" className="hub-has-scope hub-scope-message-row hub-has-part hub-part-body">
              {content.body === undefined ? (
                <p dir="auto" data-scope="message-markup" data-part="paragraph" className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-paragraph">
                  {content.text}
                  {trailing}
                </p>
              ) : (
                content.body(trailing)
              )}
            </div>
          )}
          {content.embeds !== undefined && (
            <div data-scope="message-row" data-part="embeds" className="hub-has-scope hub-scope-message-row hub-has-part hub-part-embeds">
              {content.embeds}
            </div>
          )}
          {content.attachments !== undefined && (
            <div data-scope="message-row" data-part="attachments" data-inline-meta={attachmentMeta ? "" : undefined} className="hub-has-scope hub-scope-message-row hub-has-part hub-part-attachments">
              {attachmentMeta ? (
                <div data-scope="message-row" data-part="attachment-cards" className="hub-has-scope hub-scope-message-row hub-has-part hub-part-attachment-cards">{content.attachments}</div>
              ) : content.attachments}
              {attachmentMeta && editedMarker}
              {attachmentMeta && inlineMeta}
            </div>
          )}
          {!hasText &&
            content.attachments === undefined &&
            content.embeds === undefined &&
            content.emptyLabel !== undefined && (
              <p data-scope="message-row" data-part="status" data-type="body" data-status="empty" className="hub-has-scope hub-scope-message-row hub-has-part hub-part-status">
                {content.emptyLabel}
              </p>
            )}
          {!hasText && !attachmentMeta && editedMarker}
          {!hasText && !attachmentMeta && inlineMeta}
        </>
      );
    }
    case "keyPending":
    case "contentPending":
      return (
        <p data-scope="message-row" data-part="status" data-type="body" data-status="pending" className="hub-has-scope hub-scope-message-row hub-has-part hub-part-status">
          <History aria-hidden="true" focusable={false} data-scope="message-row" data-part="status-icon" className="hub-has-scope hub-scope-message-row hub-has-part hub-part-status-icon" />
          <span>{content.label}</span>
        </p>
      );
    case "deleted":
      return (
        <p data-scope="message-row" data-part="status" data-type="body" data-status="deleted" className="hub-has-scope hub-scope-message-row hub-has-part hub-part-status">
          {content.label}
        </p>
      );
    case "malformed":
      return (
        <p data-scope="message-row" data-part="status" data-type="body" data-status="malformed" className="hub-has-scope hub-scope-message-row hub-has-part hub-part-status">
          {content.label}
        </p>
      );
  }
}
