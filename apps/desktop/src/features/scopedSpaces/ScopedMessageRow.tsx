import { Check, CheckCheck, Pencil, Trash2 } from "lucide-react";
import { useState } from "react";

import type { ScopedMessage, ScopedMessageContent } from "../../bridge/scopedMessageDto";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";

import { ScopedMessageAttachmentView } from "./ScopedMessageAttachmentView";
import { deleteScopedMessageAction, editScopedMessageAction } from "./scopedSpaceActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { scopedAccountIdPrefix } from "./scopedSpaceViewModel";

/** One message row: author/timestamp/edited marker, a state-appropriate body for every `ScopedMessageContent` kind, received attachments with their own download/save actions, and edit/delete for the local account's own messages (ADR 0055 plan slice S7b2b, brief item 5; attachments and `readOnly` added in S7b2d, brief items 1 and 3). Edit/delete never touch the row's own displayed text directly -- both call the backend then let the channel view's refetched store data replace what is shown. `readOnly` (search results, S7b2d brief item 1) suppresses only the own-message edit/delete actions; attachment download/save stay available since they are not message mutation. The meta line's delivery tick (ADR 0055 plan slice M07e2, owner decision 57) renders only when `message.delivery` is not `null` -- which the backend already limits to the local account's own messages -- one tick (`Check`) for sent, two (`CheckCheck`) for delivered; never a claim the message was read. */
export function ScopedMessageRow({
  accountId,
  spaceId,
  channelId,
  message,
  timestamp,
  readOnly = false,
}: {
  accountId: string;
  spaceId: string;
  channelId: string;
  message: ScopedMessage;
  timestamp: string;
  readOnly?: boolean;
}) {
  const { messages } = useI18n();
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState("");
  const [busy, setBusy] = useState<"idle" | "saving" | "deleting">("idle");
  const [error, setError] = useState<string | null>(null);

  const isOwn = message.authorAccountId === accountId;
  const authorLabel = scopedAccountIdPrefix(message.authorAccountId);
  const deliveryLabel =
    message.delivery === null
      ? null
      : message.delivery === "delivered"
        ? messages.scopedSpaces.messageDelivered
        : messages.scopedSpaces.messageSent;

  function beginEdit() {
    setDraft(message.content.kind === "available" ? (message.content.text ?? "") : "");
    setError(null);
    setEditing(true);
  }

  async function saveEdit() {
    const trimmed = draft.trim();
    if (trimmed.length === 0) return;
    setBusy("saving");
    setError(null);
    const result = await editScopedMessageAction(
      scopedSpaceQueryStore,
      spaceId,
      channelId,
      message.createOperationId,
      trimmed,
    );
    setBusy("idle");
    if (!result.ok) {
      setError(messages.scopedSpaces.errorMessage(result.errorCode));
      return;
    }
    setEditing(false);
  }

  async function remove() {
    setBusy("deleting");
    setError(null);
    const result = await deleteScopedMessageAction(
      scopedSpaceQueryStore,
      spaceId,
      channelId,
      message.createOperationId,
    );
    if (!result.ok) {
      setBusy("idle");
      setError(messages.scopedSpaces.errorMessage(result.errorCode));
    }
  }

  return (
    <li data-message-id={message.messageId} data-author-account-id={message.authorAccountId}>
      <div className="scoped-message-meta">
        <strong className="scoped-message-author">{authorLabel}</strong>
        <time dateTime={new Date(message.createdAtMs).toISOString()}>{timestamp}</time>
        {deliveryLabel !== null && (
          <span
            className="scoped-message-delivery"
            role="img"
            aria-label={deliveryLabel}
            title={deliveryLabel}
            data-delivered={message.delivery === "delivered" ? "true" : "false"}
          >
            {message.delivery === "delivered" ? (
              <CheckCheck aria-hidden="true" size={13} />
            ) : (
              <Check aria-hidden="true" size={13} />
            )}
          </span>
        )}
        {message.edited && (
          <span className="scoped-message-edited">{messages.scopedSpaces.editedMarker}</span>
        )}
      </div>

      {editing ? (
        <form
          className="scoped-message-edit-form"
          onSubmit={(event) => {
            event.preventDefault();
            void saveEdit();
          }}
        >
          <textarea
            value={draft}
            disabled={busy === "saving"}
            maxLength={4000}
            aria-label={messages.scopedSpaces.editMessage}
            onChange={(event) => setDraft(event.target.value)}
          />
          <div className="scoped-message-edit-actions">
            <HubButton
              type="button"
              variant="quiet"
              size="compact"
              disabled={busy === "saving"}
              onClick={() => setEditing(false)}
            >
              {messages.scopedSpaces.cancelEdit}
            </HubButton>
            <HubButton type="submit" variant="primary" size="compact" busy={busy === "saving"}>
              {busy === "saving" ? messages.scopedSpaces.editSaving : messages.scopedSpaces.saveEdit}
            </HubButton>
          </div>
        </form>
      ) : (
        <ScopedMessageContentView
          content={message.content}
          spaceId={spaceId}
          channelId={channelId}
          createOperationId={message.createOperationId}
        />
      )}

      {error !== null && (
        <p className="scoped-message-error" role="alert">
          {error}
        </p>
      )}

      {!readOnly && isOwn && !editing && message.content.kind !== "deleted" && (
        <div className="scoped-message-actions">
          <HubButton
            type="button"
            variant="quiet"
            size="compact"
            disabled={busy !== "idle"}
            onClick={beginEdit}
          >
            <Pencil aria-hidden="true" size={13} />
            {messages.scopedSpaces.editMessage}
          </HubButton>
          <HubButton
            type="button"
            variant="danger"
            size="compact"
            busy={busy === "deleting"}
            onClick={() => void remove()}
          >
            <Trash2 aria-hidden="true" size={13} />
            {busy === "deleting" ? messages.scopedSpaces.deleting : messages.scopedSpaces.deleteMessage}
          </HubButton>
        </div>
      )}
    </li>
  );
}

function ScopedMessageContentView({
  content,
  spaceId,
  channelId,
  createOperationId,
}: {
  content: ScopedMessageContent;
  spaceId: string;
  channelId: string;
  createOperationId: string;
}) {
  const { messages } = useI18n();
  switch (content.kind) {
    case "available":
      return (
        <>
          {content.text !== null && <p className="scoped-message-text">{content.text}</p>}
          {content.attachments.length > 0 && (
            <ul
              className="scoped-message-attachments"
              aria-label={messages.scopedSpaces.attachmentsLabel}
            >
              {content.attachments.map((attachment) => (
                <ScopedMessageAttachmentView
                  key={attachment.originOperationId}
                  spaceId={spaceId}
                  channelId={channelId}
                  createOperationId={createOperationId}
                  attachment={attachment}
                />
              ))}
            </ul>
          )}
          {content.text === null && content.attachments.length === 0 && (
            <p className="scoped-message-text scoped-message-placeholder">
              {messages.scopedSpaces.emptyMessageContent}
            </p>
          )}
        </>
      );
    case "keyPending":
      return (
        <p className="scoped-message-placeholder">{messages.scopedSpaces.keyPendingMessage}</p>
      );
    case "contentPending":
      return (
        <p className="scoped-message-placeholder">{messages.scopedSpaces.contentPendingMessage}</p>
      );
    case "deleted":
      return (
        <p className="scoped-message-placeholder scoped-message-deleted">
          {messages.scopedSpaces.deletedMessage}
        </p>
      );
    case "malformed":
      return (
        <p className="scoped-message-placeholder">{messages.scopedSpaces.malformedMessage}</p>
      );
    default: {
      const exhaustive: never = content;
      return exhaustive;
    }
  }
}
