import { recordRecentEmoji } from "../composer/emojiModel";
import { useNavigate } from "react-router";
import { LayoutGrid , Square } from "lucide-react";
import { groupDataSnapshot } from "../groups/groupData";
import { openWorkspaceSource } from "../workspaces/openWorkspaceSource";
import { publishWorkspaceJump } from "../workspaces/sources/workspaceJumps";
import { Copy, Flag, Forward, Info, MessagesSquare, Pencil, Pin, PinOff, Reply, SmilePlus, Trash2 } from "lucide-react";
import { PinnedMarker } from "../../shared/ui/composite/PinnedMarker";
import { ForwardedMarker } from "../../shared/ui/composite/ForwardedMarker";
import { attachmentMenuAt, withAttachmentMenu } from "../../shared/ui/viewer/attachmentMenu";
import { renderAttachments } from "../../shared/ui/viewer/AttachmentGrid";
import { posterPairs } from "../../shared/ui/viewer/senderPoster";
import { forwardPayload, type ForwardFile } from "../forward/forwardModel";
import { startForward } from "../forward/forwardStart";
import { canReportSpace, openReport, scopedMessageReport } from "../reporting/reportStore";
import { useReportStaff } from "../reporting/useReportStaff";
import { EmojiGlyph } from "../../shared/ui/EmojiGlyph";
import {
  memo, useCallback, useMemo, useRef, useState, type KeyboardEvent, type MouseEvent, type ReactNode,
} from "react";

import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { messageMarkers } from "./messageMarkers";
import { useI18n } from "../../i18n/I18nProvider";
import { UpdateYappersButton } from "../updates/UpdateYappersButton";
import { HubDeliveryTick } from "../../shared/ui/composite/HubDeliveryTick";
import { HubMessageRow, type MessageRowContent } from "../../shared/ui/composite/HubMessageRow";
import { toast } from "../../shared/ui/overlay/toast";
import { requestConfirm, useConfirm } from "../../shared/ui/overlay/useConfirm";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubInfoTip } from "../../shared/ui/primitive/HubInfoTip";
import { sendTick, type SendStatus } from "../../state/sendQueue";
import { HubContextMenuLayer, type ContextMenuPosition } from "../../shared/ui/primitive/HubMenu";
import { HubToolbar, type HubToolbarItem } from "../../shared/ui/primitive/HubToolbar";
import { announceMessage } from "../../shared/ui/primitive/liveAnnouncer";
import type { HubMenuEntry } from "../../shared/ui/primitive/menuModel";
import { SpaceReplyQuote } from "../messageBody/ReplyQuote";
import { GifCard } from "../expressions/GifCard";
import { StickerMessageView } from "./StickerMessageView";
import { useMessageBody, type MessageBodyParts } from "../messageBody/useMessageBody";
import { withPollCard } from "../messageBody/pollBody";

import { askDiscardSend } from "../composer/discardSend";
import { isReplyKey, scopedReplyOf } from "../composer/replyModel";
import { composerReplies, useCanReply } from "../composer/replyStore";

import { ScopedMessageAttachmentView } from "./ScopedMessageAttachmentView";
import { WebxdcCard } from "../webxdc/WebxdcCard";
import { useSaveYappMenuEntry } from "../webxdc/SaveYappAction";
import { useChannelApp } from "../webxdc/webxdcStore";
import { webxdcDisplayName } from "../webxdc/WebxdcCard";
import type { BringBackTarget } from "../webxdc/yappBringBack";
import { bringBackMenuEntry, bringBackToolbarItem, useBringBack } from "../webxdc/yappBringBackUi";
import { ScopedReactionBar } from "./ScopedReactionBar";
import { PollCard, spacePollVoters } from "../messageBody/PollCard";
import { scopedEndPoll, scopedSetPollVote } from "../../bridge/scopedMessagesBridge";
import { ScopedReactionPicker } from "./ScopedReactionPicker";
import { ScopedReviewNote } from "./ScopedReviewNote";
import { scopedSendKey, scopedSendQueue, useScopedPendingStatus } from "./scopedSendQueue";
import { setScopedPinAction, setScopedReactionAction } from "./scopedReactionActions";
import { deleteScopedMessageAction } from "./scopedSpaceActions";
import { scopedChannelMessagesKey } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import {
  scopedAuthor,
  scopedDeliveryTick,
  scopedMessageMutable,
  type ScopedAuthorNaming,
} from "./scopedTimelineAdapter";
import { ScopedThreadSummaryBox } from "./threads/ScopedThreadSummaryBox";
import { SafeBotRichView } from "./botMessages/BotRichView";
import { useAuthorFacts } from "./scopedAuthorFacts";
import { useThreadActions } from "./threads/ThreadActionsContext";
import { threadScopeId } from "./threads/threadModel";
import { MessageInfoDialog } from "../messages/MessageInfoDialog";
import { selectedMessageText, withSelectedTextCopy } from "../messages/messageSelectionMenu";
import { mobileMenuRowOrigin, MobileEmojiSheet, type MobileSheetOrigin } from "../../mobile/MobileEmojiSheet";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

export interface ScopedMessageRowProps {
  spaceId: string;
  channelId: string;
  channelName: string;
  message: ScopedMessage;
  localAccountId: string;
  /** Formats the row's own time, shown in the gutter of a continuation row. */
  timeFormat: Intl.DateTimeFormat;
  editing: boolean;
  highlighted: boolean;
  /** The reader holds `delete_others_messages`: Delete on other people's messages too. */
  canDeleteOthers: boolean;
  /** The reader holds `pin_messages` in this channel: Pin and Unpin. */
  canPin: boolean;
  /** The reader holds `add_reactions`: the chips toggle and the picker shows. */
  canReact: boolean;
  /** How the reactors tooltip names people (the timeline's naming rule). */
  naming: ScopedAuthorNaming;
  /** Opens the composer's edit strip for this message; null where editing is not offered (search results). */
  onEdit: ((message: ScopedMessage) => void) | null;
  /**
   * The local id of a message the send queue still holds (a pending row,
   * `scopedSendQueue.ts`), or null for a message the backend confirmed.
   */
  pendingId?: string | null;
  /** This locked message opens its run: the row carries the run's one (?), not one per row (#168). */
  keyPendingTip?: boolean;
}


/**
 * One Space message over P1E's `HubMessageRow` (design-system 6.47, 10.2):
 * its content kind, attachments as cards, the edited marker and the Space
 * double tick on the reader's own messages (never a claim of reading). The
 * hover and focus toolbar and the context menu hold the actions: Edit and
 * Delete on the reader's own messages, Delete on anyone's for a holder of
 * `delete_others_messages`, Copy text on every message with text; Add
 * reaction (the picker) for a holder of `add_reactions`, and Pin or Unpin
 * for a holder of `pin_messages` in the channel (the protocol's pin permission,
 * which the channel's overrides adjust).
 * A pinned message says so above its body; its reactions show as chips
 * under it (`ScopedReactionBar`), toggled at once and rolled back when the
 * backend refuses.
 *
 * Delete asks first ("... as their devices receive the deletion", the honest
 * scope of a peer-to-peer tombstone); Shift+click skips the question (D8).
 * The row's text changes only when the refetched page arrives; a failure
 * is a toast with Retry.
 *
 * A pending row (`pendingId`, MC3 finding F2) is a message the reader sent
 * that the backend has not confirmed yet: dimmed, with the queued or
 * sending tick and no actions; a failed one says so under its text with
 * Retry and Discard. The confirmed message takes the same row (the timeline
 * keeps its key), with the same tick box, so nothing moves.
 *
 * Memoised: the timeline re-renders a group without re-rendering its unchanged rows.
 */
export const ScopedMessageRow = memo(function ScopedMessageRow({
  spaceId,
  channelId,
  channelName,
  message,
  localAccountId,
  timeFormat,
  editing,
  highlighted,
  canDeleteOthers,
  canPin,
  canReact,
  naming,
  onEdit,
  pendingId = null,
  keyPendingTip = false,
}: ScopedMessageRowProps) {
  const { locale, messages } = useI18n();
  const navigate = useNavigate();
  const text = messages.scopedSpaces;
  const composerText = messages.composer;
  const confirm = useConfirm();
  const threads = useThreadActions();
  const [menu, setMenu] = useState<{
    position: ContextMenuPosition;
    anchor: HTMLElement | null;
    /** The text selected in the row when the menu opened; null for a menu opened without one. */
    selectedText: string | null;
    /** The actions of the file the pointer was on, null for a menu opened elsewhere. */
    fileItems: HubMenuEntry[] | null;
  } | null>(null);
  const pending = useScopedPendingStatus(pendingId);
  const own = message.authorAccountId === localAccountId;
  const staff = useReportStaff(spaceId);
  const mutable = scopedMessageMutable(message, localAccountId);
  const deletable = message.content.kind !== "deleted" && (own || canDeleteOthers);
  const copyable =
    message.content.kind === "available" && message.content.text !== null && message.content.text.trim().length > 0;
  const live = message.content.kind !== "deleted";
  const reactable = canReact && live;
  const pinnable = canPin && live;
  // A picker the toolbar or the bar opened keeps the toolbar shown; the row, for the menu's Add reaction.
  const [pickerOpen, setPickerOpen] = useState(false);
  /** The phone's reaction sheet, opened by the menu's Add reaction (a phone row has no toolbar). */
  const [phonePicker, setPhonePicker] = useState<MobileSheetOrigin | null>(null);
  // #37: when it was sent, and when this device received it.
  const [infoOpen, setInfoOpen] = useState(false);
  const rowRef = useRef<HTMLElement | null>(null);
  const { messageId } = message;
  const time = useMemo(() => ({
    label: timeFormat.format(message.createdAtMs),
    dateTime: new Date(message.createdAtMs).toISOString(),
  }), [message.createdAtMs, timeFormat]);
  const attachments = message.content.kind === "available" ? message.content.attachments : [];
  // A video's poster is one of the message's own files: it shows on the video, never as a file.
  const posters = posterPairs(message.videoPosters, attachments.length);
  // A picture a card shows (a bot embed's or the link preview's) is one of the message's own files.
  const renderAttachmentThumbnail = (index: number): ReactNode => {
    const file = attachments[index];
    return file === undefined || file.state !== "available" ? null : attachmentView(file);
  };
  // The text as the row draws it (markup, links, mentions) and the cards under it, and the line a
  // reply quotes above it (the reader's own pending message included).
  const body = useMessageBody(
    message.content.kind === "available" ? message.content.text : null,
    localAccountId,
    message.newcomer === true,
    message.references,
    { linkPreview: message.linkPreview ?? null, renderThumbnail: renderAttachmentThumbnail },
    null,
    own,
  );
  // A bot's embeds and components show only for an author whose card marks it a bot.
  const authorFacts = useAuthorFacts(spaceId, message.authorAccountId);
  // Webxdc S5: a message carrying a `.xdc` may start a mini app; the host answers which (once).
  const carriesBundle = message.content.kind === "available"
    && message.content.attachments.some((file) => file.fileName.toLowerCase().endsWith(".xdc"));
  const app = useChannelApp(spaceId, channelId, message.createOperationId, carriesBundle && pendingId === null);
  // Save fetches the bundle first when this device does not hold it, as Open does.
  const appBundle = app == null || message.content.kind !== "available" ? undefined
    : message.content.attachments.find((file) => file.originOperationId === app.bundleOriginId);
  const saveYapp = useSaveYappMenuEntry(app, appBundle === undefined ? null
    : { chat: { kind: "channel", roomId: spaceId, channelId, name: channelName }, bundle: appBundle });
  // "Bring back to chat": a reply to this Yapp's own message, so the same instance shows at the bottom.
  const bringBackTarget: BringBackTarget | null = app == null || appBundle === undefined || pendingId !== null ? null : {
    kind: "channel",
    accountId: localAccountId,
    spaceId,
    channelId,
    ...(message.threadId === undefined ? {} : { thread: message.threadId }),
    operationId: message.createOperationId,
    instance: app.instance,
    name: webxdcDisplayName(app),
    authorAccountId: message.authorAccountId,
    authorName: scopedAuthor(message.authorAccountId, naming).name,
  };
  const bringBack = useBringBack(app?.needsNewer === true ? null : bringBackTarget);
  const reply =
    message.replyTo !== null && live ? (
      <SpaceReplyQuote reply={message.replyTo} naming={naming} spaceId={spaceId} channelId={channelId} />
    ) : undefined;

  // Reply (test round 1, T20): offered on a message the reader can read that is not a pending send
  // (a deleted or unreadable one cannot be answered), while the channel's composer takes replies.
  // A message inside a thread is answered in the thread's own composer.
  const replyKey = scopedSendKey(
    spaceId,
    message.threadId === undefined ? channelId : threadScopeId(channelId, message.threadId),
  );
  const replyable = useCanReply(replyKey) && pendingId === null && message.content.kind === "available";
  const startReply = useCallback(() => {
    const answered = scopedReplyOf(message, localAccountId, scopedAuthor(message.authorAccountId, naming).name);
    if (answered !== null) composerReplies.begin(replyKey, answered);
  }, [localAccountId, message, naming, replyKey]);

  const toggleReaction = useCallback(
    async function attempt(emoji: string, present: boolean): Promise<void> {
      // Adding a reaction by its chip is a use of the emoji like picking it.
      if (present) recordRecentEmoji(emoji);
      const result = await setScopedReactionAction(
        scopedSpaceQueryStore,
        spaceId,
        channelId,
        messageId,
        emoji,
        present,
      );
      if (result.ok) return;
      toast.show({
        tone: "danger",
        title: text.reactionFailed,
        description: text.errorMessage(result.errorCode),
        dedupeKey: `scoped-reaction:${messageId}`,
        action: { label: text.retry, onAction: () => void attempt(emoji, present) },
      });
    },
    [channelId, messageId, spaceId, text],
  );

  const vote = useCallback(
    async (choices: number): Promise<boolean> => {
      try {
        await scopedSetPollVote(spaceId, channelId, messageId, choices);
        return true;
      } catch (error) {
        toast.show({
          tone: "danger",
          title: text.pollFailed,
          description: text.errorMessage(commandErrorCode(error)),
        });
        return false;
      }
    },
    [channelId, messageId, spaceId, text, toast],
  );

  const requestEndPoll = useCallback(async () => {
    const answer = await confirm({
      title: text.pollEndTitle,
      description: text.pollEndDetail,
      confirmLabel: text.pollEnd,
      tone: "danger",
      target: {
        key: `scoped-poll:${message.messageId}`,
        isCurrent: () => {
          // A thread's messages are not in the channel's cache: the thread panel keeps them current.
          if (message.threadId !== undefined) return message.poll?.canEnd === true;
          const entry = scopedSpaceQueryStore.getState().entries[scopedChannelMessagesKey(spaceId, channelId)];
          const current =
            entry?.kind === "messages"
              ? entry.messages.find((candidate) => candidate.messageId === message.messageId)
              : undefined;
          return current?.poll != null && current.poll.canEnd;
        },
      },
    });
    if (answer.status !== "confirmed") return;
    try {
      await scopedEndPoll(spaceId, channelId, messageId);
    } catch (error) {
      toast.show({
        tone: "danger",
        title: text.pollFailed,
        description: text.errorMessage(commandErrorCode(error)),
      });
    }
  }, [channelId, confirm, message.messageId, message.poll?.canEnd, message.threadId, messageId, spaceId, text, toast]);

  const setPinned = useCallback(
    async function attempt(pinned: boolean): Promise<void> {
      const result = await setScopedPinAction(scopedSpaceQueryStore, spaceId, channelId, messageId, pinned);
      if (result.ok) return;
      toast.show({
        tone: "danger",
        title: pinned ? text.pinFailed : text.unpinFailed,
        description: text.errorMessage(result.errorCode),
        dedupeKey: `scoped-pin:${messageId}`,
        action: { label: text.retry, onAction: () => void attempt(pinned) },
      });
    },
    [channelId, messageId, spaceId, text],
  );

  // The menu's Add reaction opens the toolbar's picker once the menu has closed and returned focus;
  // on a phone, which draws no toolbar, the reaction sheet out of the menu's row.
  const openPickerFromMenu = useCallback(() => {
    if (isMobileRuntime()) {
      setPhonePicker(mobileMenuRowOrigin(rowRef.current, "react"));
      return;
    }
    window.requestAnimationFrame(() => {
      rowRef.current?.querySelector<HTMLButtonElement>('[data-action="react"]')?.click();
    });
  }, []);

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
          target: {
            key: `scoped-message:${message.messageId}`,
            // The message as the store holds it now: deleted meanwhile, the question is stale.
            isCurrent: () => {
              // A thread's messages are not in the channel's cache: the thread panel keeps them current.
              if (message.threadId !== undefined) return true;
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
    [channelId, channelName, confirm, message.messageId, message.threadId, runDelete, spaceId, text],
  );

  const copyToClipboard = useCallback((value: string) => {
    void navigator.clipboard.writeText(value).then(
      () => announceMessage(text.copied),
      () => toast.show({ tone: "danger", title: text.copyFailed }),
    );
  }, [text]);

  const copyText = useCallback(() => {
    if (message.content.kind !== "available" || message.content.text === null) return;
    copyToClipboard(message.content.text);
  }, [copyToClipboard, message.content]);

  const toolbarItems: HubToolbarItem[] = [];
  if (reactable) {
    toolbarItems.push({
      id: "react",
      content: (
        <ScopedReactionPicker
          place="toolbar"
          onPick={(emoji) => void toggleReaction(emoji, true)}
          onOpenChange={setPickerOpen}
        />
      ),
    });
  }
  if (replyable) {
    toolbarItems.push({
      id: "reply",
      content: (
        <HubIconButton
          label={composerText.reply}
          size="sm"
          icon={<Reply aria-hidden="true" />}
          shortcut={{ keys: ["R"] }}
          onClick={startReply}
        />
      ),
    });
  }
  const bringBackToolbar = bringBackToolbarItem(bringBack, messages.webxdc.bringBack);
  if (bringBackToolbar !== null) toolbarItems.push(bringBackToolbar);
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
  if (pinnable) {
    toolbarItems.push({
      id: "pin",
      content: (
        <HubIconButton
          label={message.pinned ? text.unpinMessage : text.pinMessage}
          size="sm"
          icon={message.pinned ? <PinOff aria-hidden="true" /> : <Pin aria-hidden="true" />}
          onClick={() => void setPinned(!message.pinned)}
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
  if (reactable) {
    menuItems.push({
      id: "react",
      label: text.addReaction,
      icon: <SmilePlus aria-hidden="true" />,
      onSelect: openPickerFromMenu,
      quickActions: ["👍", "❤️", "😂", "🔥"].map((emoji) => ({
        id: emoji, label: `${text.addReaction} ${emoji}`, icon: <EmojiGlyph char={emoji} />,
        onSelect: () => toggleReaction(emoji, !message.reactions.some((reaction) => reaction.emoji === emoji && reaction.reactedByMe)),
      })),
    });
  }
  if (replyable) {
    menuItems.push({
      id: "reply",
      label: composerText.reply,
      icon: <Reply aria-hidden="true" />,
      onSelect: startReply,
    });
  }
  // A message of the channel starts a thread, or opens the one it has; a thread's own messages do neither.
  if (threads !== null && message.threadId === undefined && live && pendingId === null) {
    if (message.thread !== undefined) {
      const summary = message.thread;
      menuItems.push({
        id: "open-thread",
        label: messages.threads.openThread,
        icon: <MessagesSquare aria-hidden="true" />,
        onSelect: () => threads.openThread({ channelId: summary.channelId, anchor: summary.anchor, summary }),
      });
    } else if (threads.canCreate && message.content.kind === "available") {
      menuItems.push({
        id: "create-thread",
        label: messages.threads.createThread,
        icon: <MessagesSquare aria-hidden="true" />,
        onSelect: () => threads.createThread(message),
      });
    }
  }
  if (mutable && onEdit !== null) {
    menuItems.push({
      id: "edit",
      label: text.editMessage,
      icon: <Pencil aria-hidden="true" />,
      onSelect: () => onEdit(message),
    });
  }
  if (live && message.poll?.canEnd === true) {
    menuItems.push({
      id: "end-poll",
      label: text.pollEnd,
      icon: <Square aria-hidden="true" />,
      onSelect: () => void requestEndPoll(),
    });
  }
  if (copyable) {
    menuItems.push({ id: "copy", label: text.copyText, icon: <Copy aria-hidden="true" />, onSelect: copyText });
  }
  // Forward (Telegram-like): text, files and stickers; polls, mini apps, GIFs and bot cards stay.
  // A video's poster and a link preview's picture are made by the app, not the message's own files.
  const ownFiles = attachments.filter((_, index) => !posters.isPoster(index) && index !== message.linkPreview?.thumbnail);
  const forwarded = pendingId === null && message.content.kind === "available" ? forwardPayload({
    readable: ownFiles.every((file) => file.state !== "pending" && file.state !== "invalid"),
    special: message.poll != null || carriesBundle || message.content.gif != null || message.content.gifInvalid === true
      || message.botCommand !== undefined || message.botRich !== undefined,
    text: message.content.text,
    files: ownFiles.map((file): ForwardFile => ({ kind: "space", spaceId, channelId,
      createOperationId: message.createOperationId, originOperationId: file.originOperationId, fileName: file.fileName,
      mediaType: file.mediaType, plaintextBytes: file.plaintextBytes, available: file.state === "available" })),
    sticker: message.content.sticker == null || message.content.attachments.length !== 1 ? null
      : { kind: "space", spaceId, channelId, createOperationId: message.createOperationId, title: message.content.sticker.title },
  }) : null;
  if (forwarded !== null) {
    menuItems.push({
      id: "forward",
      label: messages.forward.forward,
      icon: <Forward aria-hidden="true" />,
      onSelect: () => void startForward({ accountId: localAccountId, origin: { kind: "channel", spaceId, channelId }, payload: forwarded },
        confirm, messages.forward),
    });
  }
  const bringBackEntry = bringBackMenuEntry(bringBack, messages.webxdc.bringBack);
  if (bringBackEntry !== null) menuItems.push(bringBackEntry);
  if (saveYapp !== null) menuItems.push(saveYapp);
  if (pending === undefined) {
    menuItems.push({ id: "info", label: messages.messages.messageInfo, icon: <Info aria-hidden="true" />, onSelect: () => setInfoOpen(true) });
  }
  if (!isMobileRuntime() && pendingId === null && live) menuItems.push({
    id: "open-workspace", label: messages.workspaces.openInCanvas, icon: <LayoutGrid aria-hidden="true" />,
    onSelect: () => {
      const group = groupDataSnapshot().accountId === localAccountId ? groupDataSnapshot().groups.find(row => row.groupId === spaceId) : undefined;
      const source = group ? { kind: "group" as const, groupId: spaceId, channelId } : { kind: "channel" as const, spaceId, channelId };
      const opened = openWorkspaceSource({ accountId: localAccountId, source, title: group?.name || channelName, locale, navigate });
      if (opened.status === "opened") publishWorkspaceJump(localAccountId, spaceId, channelId, message.messageId);
    },
  });
  if (pinnable) {
    menuItems.push({
      id: "pin",
      label: message.pinned ? text.unpinMessage : text.pinMessage,
      icon: message.pinned ? <PinOff aria-hidden="true" /> : <Pin aria-hidden="true" />,
      onSelect: () => void setPinned(!message.pinned),
    });
  }
  // The Space's owner, Admins and moderators cannot be reported (0.0.1 test #49).
  const reportable =
    !own && live && pendingId === null && canReportSpace(spaceId) && !staff.has(message.authorAccountId);
  if ((deletable || reportable) && menuItems.length > 0) {
    menuItems.push({ kind: "separator", id: "danger" });
  }
  if (reportable) {
    menuItems.push({
      id: "report",
      label: messages.reporting.report,
      tone: "danger",
      icon: <Flag aria-hidden="true" />,
      onSelect: () => openReport(scopedMessageReport(spaceId, channelId, message.createOperationId,
        message.authorAccountId, messages.reporting.unknownPerson)),
    });
  }
  if (deletable) {
    menuItems.push({
      id: "delete",
      label: text.deleteMessage,
      tone: "danger",
      icon: <Trash2 aria-hidden="true" />,
      onSelect: () => void requestDelete(),
    });
  }

  if (pending !== undefined && pendingId !== null) {
    // The same element as a confirmed row's first child, so confirming keeps the DOM row.
    const extras = {
      composer: composerText,
      body,
      reply,
      discard: () => void askDiscardSend(confirm, scopedSendQueue, pendingId, composerText),
    };
    return <>{pendingMessageRow(pendingId, message, pending, time, text, extras)}</>;
  }

  const tick = scopedDeliveryTick(message);
  const appChat = { kind: "channel" as const, roomId: spaceId, channelId, name: channelName };
  const bodyWithPoll: MessageBodyParts = message.poll == null || !live
    ? body
    : withPollCard(
        body,
        <PollCard
          poll={message.poll}
          naming={naming}
          voters={spacePollVoters(spaceId, channelId, message.messageId)}
          onVote={vote}
          disabled={!live}
        />,
      );
  const attachmentView = (attachment: ScopedAvailableAttachment): ReactNode =>
    app !== undefined && app !== null && attachment.originOperationId === app.bundleOriginId ? (
      // A mini app's bundle shows as its card, never as a file (as in a DM).
      <WebxdcCard
        key={attachment.originOperationId}
        instance={app}
        chat={appChat}
        selfName={scopedAuthor(localAccountId, naming).name}
        senderName={scopedAuthor(message.authorAccountId, naming).name}
        bundle={attachment}
      />
    ) : (
      <ScopedMessageAttachmentView
        key={attachment.originOperationId}
        accountId={localAccountId}
        spaceId={spaceId}
        channelId={channelId}
        createOperationId={message.createOperationId}
        attachment={attachment}
        channelName={channelName}
        received={!own}
        automatic={message.newcomer !== true}
        newcomerSentAtMs={message.newcomer === true ? message.createdAtMs : undefined}
        senderName={scopedAuthor(message.authorAccountId, naming).name}
        senderAccountId={message.authorAccountId}
        posterAttachment={attachments[posters.posterOf(attachments.indexOf(attachment)) ?? -1]}
      />
    );
  const botRich = live && authorFacts?.bot === true && message.botRich !== undefined ? message.botRich : null;
  // An embed's thumbnail is one of the message's own files: it shows in its card, not again below.
  const thumbnails = new Set([
    ...[...(botRich?.embeds ?? []).map((embed) => embed.thumbnail), message.linkPreview?.thumbnail].flatMap(
      (index) => (index === undefined || attachments[index] === undefined
        || attachments[index].state !== "available"
        ? [] : [attachments[index].originOperationId]),
    ),
    ...attachments.filter((_, index) => posters.isPoster(index)).map((file) => file.originOperationId),
  ]);
  const bodyWithBot: MessageBodyParts = botRich === null
    ? bodyWithPoll
    : {
        ...bodyWithPoll,
        embeds: (
          <>
            {bodyWithPoll.embeds}
            <SafeBotRichView
              rich={botRich}
              botName={scopedAuthor(message.authorAccountId, naming).name}
              accountId={localAccountId}
              spaceId={spaceId}
              channelId={channelId}
              createOperationId={message.createOperationId}
              live={live}
              renderThumbnail={renderAttachmentThumbnail}
            />
          </>
        ),
      };
  const content = rowContent(
    message,
    text,
    (attachment) => (thumbnails.has(attachment.originOperationId) ? null : attachmentView(attachment)),
    bodyWithBot,
    keyPendingTip && message.content.kind === "keyPending" ? keyPendingInfoTip(text) : undefined,
    (attachment, fallback) => {
      const sticker = message.content.kind === "available" ? message.content.sticker : null;
      if (sticker === undefined || sticker === null) return null;
      return (
        <StickerMessageView
          spaceId={spaceId}
          channelId={channelId}
          createOperationId={message.createOperationId}
          attachment={attachment}
          sticker={sticker}
          fallback={fallback}
          sender={message.authorAccountId}
          nameOf={(account) => scopedAuthor(account, naming).name}
        />
      );
    },
  );

  function openMenuFromPointer(event: MouseEvent<HTMLElement>) {
    // A window opened from the row (the file viewer) is a portal: its menu is its own.
    if (!(event.target instanceof Node) || !event.currentTarget.contains(event.target)) return;
    const selectedText = selectedMessageText(
      event.currentTarget,
      event.target,
      window.getSelection(),
    );
    const fileItems = attachmentMenuAt(event.target);
    if (menuItems.length === 0 && selectedText === null && fileItems === null) return;
    event.preventDefault();
    rowRef.current = event.currentTarget;
    if (selectedText === null) event.currentTarget.focus({ preventScroll: true });
    setMenu({
      position: { x: event.clientX, y: event.clientY },
      anchor: null,
      selectedText,
      fileItems,
    });
  }

  function openMenuFromKeyboard(event: KeyboardEvent<HTMLElement>) {
    // R on the focused row answers it.
    if (replyable && event.target === event.currentTarget && isReplyKey(event)) {
      event.preventDefault();
      startReply();
      return;
    }
    if (event.key !== "ContextMenu" && !(event.shiftKey && event.key === "F10")) return;
    // On a file of the row (its focused open button), the menu opens with the file's actions.
    const onFile = event.target !== event.currentTarget && event.target instanceof HTMLElement
      && event.currentTarget.contains(event.target);
    const fileItems = onFile ? attachmentMenuAt(event.target) : null;
    if (event.target !== event.currentTarget && fileItems === null) return;
    if (menuItems.length === 0 && fileItems === null) return;
    event.preventDefault();
    rowRef.current = event.currentTarget;
    const anchor = fileItems !== null && event.target instanceof HTMLElement ? event.target : event.currentTarget;
    const rect = anchor.getBoundingClientRect();
    setMenu({
      position: { x: rect.left, y: rect.bottom },
      anchor,
      selectedText: null,
      fileItems,
    });
  }

  return (
    <>
      <HubMessageRow
        messageKey={message.messageId}
        content={content}
        edited={messageMarkers(message, text)}
        own={own}
        time={time}
        editing={editing}
        highlighted={highlighted}
        mentioned={!own && (body.mentionsReader || message.replyTo?.mentionsReader === true)}
        reply={reply}
        tick={
          tick === null ? undefined : (
            <>
              <HubDeliveryTick
                state={tick}
                label={tick === "delivered" ? text.messageDelivered : text.messageSent}
                description={tick === "delivered" ? text.messageDeliveredDescription : text.messageSentDescription}
              />
              {/* The state in words beside the tick, for the concepts that write it (Relay's "SENT"). */}
              <span data-scope="space-message" data-part="tick-label" data-type="micro" aria-hidden="true" className="hub-has-scope hub-scope-space-message hub-has-part hub-part-tick-label">
                {tick === "delivered" ? text.messageDelivered : text.messageSent}
              </span>
            </>
          )
        }
        toolbar={
          toolbarItems.length === 0 ? undefined : <HubToolbar items={toolbarItems} label={text.messageActions} />
        }
        actionsOpen={menu !== null || pickerOpen || phonePicker !== null}
        marker={
          (message.pinned && live) || (message.forwarded === true && live) ? (
            <>
              {message.pinned && <PinnedMarker label={text.pinnedMarker} />}
              {message.forwarded === true && <ForwardedMarker label={messages.forward.forwarded} />}
            </>
          ) : undefined
        }
        reactions={
          live ? (
            <>
              <ScopedReactionBar
                target={{ spaceId, channelId, messageId }}
                reactions={message.reactions}
                naming={naming}
                onToggle={reactable ? (emoji, present) => void toggleReaction(emoji, present) : null}
                onPickerOpenChange={setPickerOpen}
              />
              {message.thread !== undefined && message.threadId === undefined && (
                <ScopedThreadSummaryBox thread={message.thread} naming={naming} />
              )}
              {message.review != null && (
                <ScopedReviewNote
                  spaceId={spaceId}
                  channelId={channelId}
                  message={message}
                  review={message.review}
                  localAccountId={localAccountId}
                  canDeleteOthers={canDeleteOthers}
                  onDelete={() => void requestDelete()}
                />
              )}
            </>
          ) : undefined
        }
        data-review={message.review != null ? "" : undefined}
        aria-haspopup={menuItems.length === 0 ? undefined : "menu"}
        onContextMenu={openMenuFromPointer}
        onKeyDown={openMenuFromKeyboard}
      />
      {menu !== null && (
        <HubContextMenuLayer
          label={text.messageActions}
          items={withSelectedTextCopy(
            withAttachmentMenu(menuItems, menu.fileItems, messages.forward.fileActions),
            menu.selectedText,
            messages.common.textEditing.copy,
            copyToClipboard,
            <Copy aria-hidden="true" />,
          )}
          position={menu.position}
          anchor={menu.anchor}
          onClose={() => setMenu(null)}
        />
      )}
      {infoOpen && <MessageInfoDialog open onClose={() => setInfoOpen(false)} sentAtMs={message.createdAtMs}
        receivedAtMs={own ? null : (message.receivedAtMs ?? null)} />}
      {phonePicker !== null && reactable && (
        <MobileEmojiSheet
          opener={phonePicker.opener}
          from={phonePicker.from}
          label={text.reactionPickerLabel}
          onClose={() => setPhonePicker(null)}
          onPick={(emoji) => void toggleReaction(emoji, true)}
        />
      )}
    </>
  );
});

/**
 * A message the send queue still holds, as the row it will be once
 * confirmed: dimmed (`data-pending`), its tick in the same box, no actions;
 * a failed one adds the reason with Retry and Discard under its text. `extras.discard` asks
 * before the message is dropped (`askDiscardSend`).
 */
export function pendingMessageRow(
  localId: string,
  message: ScopedMessage,
  status: SendStatus,
  time: { label: string; dateTime: string },
  text: SpacesText,
  extras: { composer: ReturnType<typeof useI18n>["messages"]["composer"]; body: MessageBodyParts; reply: ReactNode; discard: () => void },
) {
  const tick = sendTick(status.state);
  const label =
    tick === "queued" ? text.messageQueued : tick === "failed" ? text.messageNotSent : text.messageSending;
  async function retry() {
    if (status.errorCode !== "scoped_channel_unverified") return scopedSendQueue.retry(localId);
    const isCurrent = () => scopedSendQueue.store.getState().status[localId] === status;
    const answer = await requestConfirm({
      title: text.messageNotSent,
      description: text.errorMessage(status.errorCode),
      details: message.content.kind === "available" ? message.content.text : null,
      confirmLabel: text.send,
      tone: "danger",
      target: { key: `retry-send:${localId}`, isCurrent },
    });
    if (answer.status === "confirmed" && isCurrent()) scopedSendQueue.retry(localId, status.errorCode);
  }
  return (
    <HubMessageRow
      messageKey={message.messageId}
      content={rowContent(message, text, () => null, extras.body)}
      reply={extras.reply}
      own
      time={time}
      data-pending={status.state}
      tick={
        <>
          <HubDeliveryTick state={tick} label={label} />
          <span data-scope="space-message" data-part="tick-label" data-type="micro" aria-hidden="true" className="hub-has-scope hub-scope-space-message hub-has-part hub-part-tick-label">
            {label}
          </span>
        </>
      }
      reactions={
        status.state === "failed" ? (
          <p data-scope="space-message" data-part="failed" data-type="caption" role="status" className="hub-has-scope hub-scope-space-message hub-has-part hub-part-failed">
            <span data-scope="space-message" data-part="failed-text" className="hub-has-scope hub-scope-space-message hub-has-part hub-part-failed-text">
              {status.discard === "pending" ? extras.composer.discardSendPending
                : status.discard === "failed" ? extras.composer.discardSendFailed
                : text.sendFailed(text.errorMessage(status.errorCode))}
            </span>
            {status.discard === undefined && <HubButton variant="link" size="xs" onClick={() => void retry()}>
              {text.retry}
            </HubButton>}
            <HubButton variant="link" size="xs" disabled={status.discard === "pending"} onClick={extras.discard}>
              {status.discard === "failed" ? extras.composer.discardSendRetry : text.discardMessage}
            </HubButton>
          </p>
        ) : undefined
      }
    />
  );
}

type SpacesText = ReturnType<typeof useI18n>["messages"]["scopedSpaces"];

/** Forward behaviour: the same line a DM from a newer Yappers shows. */
function NeedsNewerVersionLabel() {
  return <>{useI18n().messages.messages.needsNewerVersion}</>;
}
type ScopedAvailableAttachment = Extract<ScopedMessage["content"], { kind: "available" }>["attachments"][number];

/**
 * The row body for each content kind (design-system 6.47; pending history is never "empty"). An
 * available message draws its text as `body` says (markup, links, mentions, the cards under it).
 */
export function rowContent(
  message: ScopedMessage,
  text: SpacesText,
  renderAttachment: (attachment: ScopedAvailableAttachment) => ReactNode,
  body: MessageBodyParts,
  /** The run's one (?), for a locked message that opens it (#168). */
  tip?: ReactNode,
  /** Draws a sticker; `fallback` is its ordinary attachment card, for a sticker that fails. */
  renderSticker?: (attachment: ScopedAvailableAttachment, fallback: ReactNode) => ReactNode,
): MessageRowContent {
  const content = message.content;
  switch (content.kind) {
    case "available": {
      const gif = (content.gif !== undefined && content.gif !== null)
        || content.gifInvalid === true;
      const sticker = !gif && content.sticker !== undefined && content.sticker !== null
        && content.attachments.length === 1
        && content.attachments[0].state === "available"
        ? renderSticker?.(content.attachments[0], renderAttachment(content.attachments[0]))
        : undefined;
      const expression = gif || sticker !== undefined;
      return {
        kind: "available",
        text: expression ? null : body.text,
        body: expression ? undefined : body.body,
        embeds: gif ? (
          <GifCard
            gif={content.gif}
            invalid={content.gifInvalid === true}
            messageId={message.messageId}
          />
        ) : sticker !== undefined ? sticker : body.embeds,
        attachments: expression || content.attachments.length === 0
          ? undefined
          : renderAttachments(content.attachments, renderAttachment),
        emptyLabel: text.emptyMessageContent,
      };
    }
    case "keyPending":
      return { kind: "keyPending", label: text.keyPendingMessage, tip };
    case "contentPending":
      return { kind: "contentPending", label: text.contentPendingMessage };
    case "deleted":
      return { kind: "deleted", label: text.deletedMessage };
    case "malformed":
      return { kind: "malformed", label: text.malformedMessage };
    case "needsNewerVersion":
      return {
        kind: "needsNewerVersion",
        label: <NeedsNewerVersionLabel />,
        action: <UpdateYappersButton />,
      };
    case "locked":
      return { kind: "contentPending", label: text.contentPendingMessage };
  }
}

/**
 * The one (?) of a run of locked messages (#168), on the run's first row: where the key comes
 * from, that it can take a few minutes, and that the message opens on its own.
 */
export function keyPendingInfoTip(text: SpacesText): ReactNode {
  return <HubInfoTip label={text.keyPendingTipLabel}>{text.keyPendingTipNote}</HubInfoTip>;
}
