import { Copy, Pencil, Trash2 } from "lucide-react";
import { useCallback, useState, type KeyboardEvent, type MouseEvent, type ReactNode } from "react";

import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { useI18n } from "../../i18n/I18nProvider";
import { HubDeliveryTick } from "../../shared/ui/composite/HubDeliveryTick";
import { HubMessageRow, type MessageRowContent } from "../../shared/ui/composite/HubMessageRow";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubContextMenuLayer, type ContextMenuPosition } from "../../shared/ui/primitive/HubMenu";
import { HubToolbar, type HubToolbarItem } from "../../shared/ui/primitive/HubToolbar";
import { announceMessage } from "../../shared/ui/primitive/liveAnnouncer";
import type { HubMenuEntry } from "../../shared/ui/primitive/menuModel";

import { ScopedMessageAttachmentView } from "./ScopedMessageAttachmentView";
import { deleteScopedMessageAction } from "./scopedSpaceActions";
import { scopedChannelMessagesKey } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { scopedDeliveryTick, scopedMessageMutable } from "./scopedTimelineAdapter";

export interface ScopedMessageRowProps {
  spaceId: string;
  channelId: string;
  channelName: string;
  message: ScopedMessage;
  localAccountId: string;
  /** The row's own time, shown in the gutter of a continuation row. */
  time: { label: string; dateTime: string };
  editing: boolean;
  highlighted: boolean;
  /** The reader holds `delete_others_messages`: Delete on other people's messages too. */
  canDeleteOthers: boolean;
  /** Opens the composer's edit strip for this message; null where editing is not offered (search results). */
  onEdit: ((message: ScopedMessage) => void) | null;
  /** The delivery tick's place: its own column (default) or after the text. */
  metaPlacement?: "end" | "inline";
}

/**
 * One Space message over P1E's `HubMessageRow` (design-system 6.47, 10.2):
 * its content kind, attachments as cards, the edited marker and the Space
 * double tick on the reader's own messages (never a claim of reading). The
 * hover and focus toolbar and the context menu hold the actions: Edit and
 * Delete on the reader's own messages, Delete on anyone's for a holder of
 * `delete_others_messages`, Copy text on every message with text.
 *
 * Delete asks first ("... as their devices receive the deletion", the honest
 * scope of a peer-to-peer tombstone); Shift+click skips the question (D8).
 * The row's text changes only when the refetched page arrives; a failure
 * is a toast with Retry.
 */
export function ScopedMessageRow({
  spaceId,
  channelId,
  channelName,
  message,
  localAccountId,
  time,
  editing,
  highlighted,
  canDeleteOthers,
  onEdit,
  metaPlacement = "end",
}: ScopedMessageRowProps) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const confirm = useConfirm();
  const [menu, setMenu] = useState<{ position: ContextMenuPosition; anchor: HTMLElement | null } | null>(null);
  const own = message.authorAccountId === localAccountId;
  const mutable = scopedMessageMutable(message, localAccountId);
  const deletable = message.content.kind !== "deleted" && (own || canDeleteOthers);
  const copyable =
    message.content.kind === "available" && message.content.text !== null && message.content.text.trim().length > 0;

  const runDelete = useCallback(
    async function attempt(): Promise<void> {
      const result = await deleteScopedMessageAction(
        scopedSpaceQueryStore,
        spaceId,
        channelId,
        message.createOperationId,
      );
      if (result.ok) return;
      toast.show({
        tone: "danger",
        title: text.deleteFailed,
        description: text.errorMessage(result.errorCode),
        dedupeKey: `scoped-delete:${message.messageId}`,
        action: { label: text.retry, onAction: () => void attempt() },
      });
    },
    [channelId, message.createOperationId, message.messageId, spaceId, text],
  );

  const requestDelete = useCallback(
    async (from?: { shiftKey: boolean }) => {
      const answer = await confirm(
        {
          title: text.deleteMessageTitle,
          description: text.deleteMessageDetail(channelName),
          confirmLabel: text.deleteMessage,
          tone: "danger",
          allowShiftSkip: true,
          target: {
            key: `scoped-message:${message.messageId}`,
            // The message as the store holds it now: deleted meanwhile, the question is stale.
            isCurrent: () => {
              const entry = scopedSpaceQueryStore.getState().entries[scopedChannelMessagesKey(spaceId, channelId)];
              const current =
                entry?.kind === "messages"
                  ? entry.messages.find((candidate) => candidate.messageId === message.messageId)
                  : undefined;
              return current !== undefined && current.content.kind !== "deleted";
            },
          },
        },
        from,
      );
      if (answer.status === "confirmed") await runDelete();
    },
    [channelId, channelName, confirm, message.messageId, runDelete, spaceId, text],
  );

  const copyText = useCallback(() => {
    if (message.content.kind !== "available" || message.content.text === null) return;
    void navigator.clipboard.writeText(message.content.text).then(
      () => announceMessage(text.copied),
      () => toast.show({ tone: "danger", title: text.copyFailed }),
    );
  }, [message.content, text]);

  const toolbarItems: HubToolbarItem[] = [];
  if (mutable && onEdit !== null) {
    toolbarItems.push({
      id: "edit",
      content: (
        <HubIconButton
          label={text.editMessage}
          size="sm"
          icon={<Pencil aria-hidden="true" />}
          onClick={() => onEdit(message)}
        />
      ),
    });
  }
  if (deletable) {
    toolbarItems.push({
      id: "delete",
      content: (
        <HubIconButton
          label={text.deleteMessage}
          size="sm"
          tone="danger"
          icon={<Trash2 aria-hidden="true" />}
          onClick={(event: MouseEvent<HTMLButtonElement>) => void requestDelete({ shiftKey: event.shiftKey })}
        />
      ),
    });
  }

  const menuItems: HubMenuEntry[] = [];
  if (mutable && onEdit !== null) {
    menuItems.push({
      id: "edit",
      label: text.editMessage,
      icon: <Pencil aria-hidden="true" />,
      onSelect: () => onEdit(message),
    });
  }
  if (copyable) {
    menuItems.push({ id: "copy", label: text.copyText, icon: <Copy aria-hidden="true" />, onSelect: copyText });
  }
  if (deletable) {
    if (menuItems.length > 0) menuItems.push({ kind: "separator", id: "danger" });
    menuItems.push({
      id: "delete",
      label: text.deleteMessage,
      tone: "danger",
      icon: <Trash2 aria-hidden="true" />,
      onSelect: () => void requestDelete(),
    });
  }

  const tick = scopedDeliveryTick(message);
  const content = rowContent(message, text, (attachment) => (
    <ScopedMessageAttachmentView
      key={attachment.originOperationId}
      spaceId={spaceId}
      channelId={channelId}
      createOperationId={message.createOperationId}
      attachment={attachment}
    />
  ));

  function openMenuFromPointer(event: MouseEvent<HTMLElement>) {
    if (menuItems.length === 0 || hasTextSelection()) return;
    event.preventDefault();
    event.currentTarget.focus({ preventScroll: true });
    setMenu({ position: { x: event.clientX, y: event.clientY }, anchor: null });
  }

  function openMenuFromKeyboard(event: KeyboardEvent<HTMLElement>) {
    if (menuItems.length === 0) return;
    if (event.key !== "ContextMenu" && !(event.shiftKey && event.key === "F10")) return;
    if (event.target !== event.currentTarget) return;
    event.preventDefault();
    const rect = event.currentTarget.getBoundingClientRect();
    setMenu({ position: { x: rect.left, y: rect.bottom }, anchor: event.currentTarget });
  }

  return (
    <>
      <HubMessageRow
        messageKey={message.messageId}
        content={content}
        edited={message.edited && message.content.kind === "available" ? text.editedMarker : undefined}
        own={own}
        time={time}
        editing={editing}
        highlighted={highlighted}
        tick={
          tick === null ? undefined : (
            <>
              <HubDeliveryTick
                state={tick}
                label={tick === "delivered" ? text.messageDelivered : text.messageSent}
                description={tick === "delivered" ? text.messageDeliveredDescription : text.messageSentDescription}
              />
              {/* The state in words beside the tick, for the concepts that write it (Relay's "SENT"). */}
              <span data-scope="space-message" data-part="tick-label" data-type="micro" aria-hidden="true">
                {tick === "delivered" ? text.messageDelivered : text.messageSent}
              </span>
            </>
          )
        }
        metaPlacement={metaPlacement}
        toolbar={
          toolbarItems.length === 0 ? undefined : <HubToolbar items={toolbarItems} label={text.messageActions} />
        }
        aria-haspopup={menuItems.length === 0 ? undefined : "menu"}
        onContextMenu={openMenuFromPointer}
        onKeyDown={openMenuFromKeyboard}
      />
      {menu !== null && (
        <HubContextMenuLayer
          label={text.messageActions}
          items={menuItems}
          position={menu.position}
          anchor={menu.anchor}
          onClose={() => setMenu(null)}
        />
      )}
    </>
  );
}

function hasTextSelection(): boolean {
  const selection = window.getSelection();
  return selection !== null && !selection.isCollapsed && selection.toString().trim().length > 0;
}

type SpacesText = ReturnType<typeof useI18n>["messages"]["scopedSpaces"];
type ScopedAvailableAttachment = Extract<ScopedMessage["content"], { kind: "available" }>["attachments"][number];

/** The row body for each content kind (design-system 6.47; pending history is never "empty"). */
export function rowContent(
  message: ScopedMessage,
  text: SpacesText,
  renderAttachment: (attachment: ScopedAvailableAttachment) => ReactNode,
): MessageRowContent {
  const content = message.content;
  switch (content.kind) {
    case "available":
      return {
        kind: "available",
        text: content.text,
        attachments: content.attachments.length === 0 ? undefined : <>{content.attachments.map(renderAttachment)}</>,
        emptyLabel: text.emptyMessageContent,
      };
    case "keyPending":
      return { kind: "keyPending", label: text.keyPendingMessage };
    case "contentPending":
      return { kind: "contentPending", label: text.contentPendingMessage };
    case "deleted":
      return { kind: "deleted", label: text.deletedMessage };
    case "malformed":
      return { kind: "malformed", label: text.malformedMessage };
  }
}
