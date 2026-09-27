// Message row (design-system 6.47): one message inside a group. The body is
// selectable plain text with preserved line breaks in its own direction;
// placeholder kinds say why there is no text. The hover and focus toolbar is
// an overlay at the row's top-end corner and takes no space; the gutter (the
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
import { useContext, useId, type HTMLAttributes, type ReactNode } from "react";

import { MessageGroupContext } from "./HubMessageGroup";

/** What the row shows (the Spaces content kinds; direct messages use `available`). */
export type MessageRowContent =
  | { kind: "available"; text: string | null; attachments?: ReactNode; emptyLabel?: string }
  | { kind: "keyPending"; label: string }
  | { kind: "contentPending"; label: string }
  | { kind: "deleted"; label: string }
  | { kind: "malformed"; label: string };

export interface HubMessageRowProps extends Omit<HTMLAttributes<HTMLElement>, "content" | "title"> {
  /** The message's stable key: `data-key`, used by the timeline's anchoring and jumps. */
  messageKey: string;
  content: MessageRowContent;
  /** The edited marker's text ("edited"); absent while the message is unedited. */
  edited?: string;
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
  /** The reaction bar under the body and attachments. */
  reactions?: ReactNode;
  /** The message is being edited in the composer (a static ring). */
  editing?: boolean;
  /** A jump-to-message highlight (2 s, owned by the timeline). */
  highlighted?: boolean;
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
  reactions,
  editing = false,
  highlighted = false,
  time,
  ...articleProps
}: HubMessageRowProps) {
  const group = useContext(MessageGroupContext);
  const timeId = useId();
  const mainId = useId();
  const metaId = useId();
  const nameIds = [group?.authorId, time !== undefined ? timeId : group?.timeId].filter(
    (id): id is string => id !== undefined,
  );
  const inlineMeta =
    metaPlacement === "inline" && tick !== undefined && tick !== null ? (
      <span id={metaId} data-scope="message-row" data-part="meta" data-placement="inline">
        {tick}
      </span>
    ) : null;
  return (
    <article
      tabIndex={0}
      aria-labelledby={nameIds.length > 0 ? nameIds.join(" ") : undefined}
      aria-describedby={tick === undefined || tick === null ? mainId : `${mainId} ${metaId}`}
      {...articleProps}
      data-scope="message-row"
      data-part="row"
      data-key={messageKey}
      data-kind={content.kind}
      data-own={own ? "" : undefined}
      data-editing={editing ? "" : undefined}
      data-highlighted={highlighted ? "" : undefined}
      data-meta={metaPlacement === "inline" ? "inline" : undefined}
      data-actions-open={actionsOpen ? "" : undefined}
    >
      <div data-scope="message-row" data-part="gutter">
        {time !== undefined && (
          <time id={timeId} data-scope="message-row" data-part="time" data-type="meta" dateTime={time.dateTime}>
            {time.label}
          </time>
        )}
      </div>
      <div id={mainId} data-scope="message-row" data-part="main">
        {marker !== undefined && (
          <p data-scope="message-row" data-part="marker" data-type="meta">
            {marker}
          </p>
        )}
        <MessageRowBody content={content} edited={edited} inlineMeta={inlineMeta} />
        {reactions}
      </div>
      {metaPlacement === "end" && (
        <div id={metaId} data-scope="message-row" data-part="meta">
          {tick}
        </div>
      )}
      {toolbar !== undefined && (
        <div data-scope="message-row" data-part="toolbar">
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
  edited: string | undefined;
  /** The inline tick, after the text (or after the attachments without text). */
  inlineMeta: ReactNode;
}) {
  const editedMarker =
    edited === undefined ? null : (
      // UI text inside a user-text paragraph: isolated, so it never sets or joins the text's direction.
      <bdi data-scope="message-row" data-part="edited" data-type="meta">
        {edited}
      </bdi>
    );
  switch (content.kind) {
    case "available": {
      const hasText = content.text !== null && content.text.length > 0;
      return (
        <>
          {hasText && (
            <p data-scope="message-row" data-part="body" data-type="body" dir="auto" data-selectable="">
              {content.text}
              {/* A real space, so the text and the marker never run together when read out. */}
              {editedMarker === null ? null : " "}
              {editedMarker}
              {inlineMeta === null ? null : " "}
              {inlineMeta}
            </p>
          )}
          {content.attachments !== undefined && (
            <div data-scope="message-row" data-part="attachments">
              {content.attachments}
            </div>
          )}
          {!hasText && content.attachments === undefined && content.emptyLabel !== undefined && (
            <p data-scope="message-row" data-part="status" data-type="body" data-status="empty">
              {content.emptyLabel}
            </p>
          )}
          {!hasText && editedMarker}
          {!hasText && inlineMeta}
        </>
      );
    }
    case "keyPending":
    case "contentPending":
      return (
        <p data-scope="message-row" data-part="status" data-type="body" data-status="pending">
          <History aria-hidden="true" focusable={false} data-scope="message-row" data-part="status-icon" />
          <span>{content.label}</span>
        </p>
      );
    case "deleted":
      return (
        <p data-scope="message-row" data-part="status" data-type="body" data-status="deleted">
          {content.label}
        </p>
      );
    case "malformed":
      return (
        <p data-scope="message-row" data-part="status" data-type="body" data-status="malformed">
          {content.label}
        </p>
      );
  }
}
