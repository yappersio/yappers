import { ArrowUp, CirclePlus, Paperclip, Plus } from "lucide-react";
import { useEffect, useMemo, useRef, useState, type ReactNode, type Ref } from "react";

import type { SpaceAttachmentSelection } from "../../bridge/backend";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { useI18n } from "../../i18n/I18nProvider";
import type { ExperienceId } from "../../shared/theme/experiences";
import { useAppearance } from "../../shared/theme/useAppearance";
import {
  HubComposer,
  type ComposerContext,
  type ComposerFeedback,
  type ComposerSendState,
} from "../../shared/ui/composite/HubComposer";
import { HubKbd } from "../../shared/ui/primitive/HubKbd";
import { AttachmentTray } from "../../shared/ui/viewer/AttachmentTray";
import { trayProblem } from "../../shared/ui/viewer/trayModel";
import { installDroppedInputTrace, TRACE_LATENCY, traceLatency } from "../../shared/trace/latencyTrace";

import { ChatSecurityNote, type ChatSecurityWording } from "./ChatSecurityNote";
import {
  discardScopedAttachmentSelection,
  pickScopedAttachments,
  removeScopedAttachmentFile,
  sendScopedAttachmentsAction,
} from "./scopedAttachmentActions";
import { scopedSendQueue } from "./scopedSendQueue";
import { editScopedMessageAction } from "./scopedSpaceActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { ScopedTypingLine } from "./ScopedTypingLine";
import { useScopedTypingSender } from "./useScopedTypingSender";

/** The channel message limit in characters (design-system 10.2); the counter shows from 3,600. */
export const SCOPED_MESSAGE_MAX_LENGTH = 4_000;
const COUNTER_FROM = 3_600;

/** Drafts per Space and channel for this session, oldest first (bounded). */
const DRAFTS = 100;
const drafts = new Map<string, string>();

function draftKey(spaceId: string, channelId: string): string {
  return `${spaceId}:${channelId}`;
}

/** The draft of a channel's composer this session, if any. */
export function scopedDraft(spaceId: string, channelId: string): string {
  return drafts.get(draftKey(spaceId, channelId)) ?? "";
}

function keepDraft(spaceId: string, channelId: string, value: string): void {
  const key = draftKey(spaceId, channelId);
  drafts.delete(key);
  if (value.length === 0) return;
  drafts.set(key, value);
  if (drafts.size <= DRAFTS) return;
  const oldest = drafts.keys().next().value;
  if (oldest !== undefined) drafts.delete(oldest);
}

/** Each concept's attach and send glyphs (design-system 6.50 lets the skin choose them); the DM composer wears the same. */
export const COMPOSER_GLYPHS: Partial<Record<ExperienceId, { attach: ReactNode; send?: ReactNode }>> = {
  sky: { attach: <CirclePlus focusable={false} /> },
  night: { attach: <Plus focusable={false} /> },
  lens: { attach: <Plus focusable={false} />, send: <ArrowUp focusable={false} /> },
  horizon: { attach: <Paperclip focusable={false} /> },
  pixel: { attach: <CirclePlus focusable={false} /> },
  relay: { attach: <Plus focusable={false} /> },
};

export interface ScopedComposerProps {
  spaceId: string;
  channelId: string;
  channelName: string;
  readOnly: boolean;
  /** The reader's own message being edited in this composer (the edit strip), or null. */
  editing: ScopedMessage | null;
  /** Up in an empty composer: edit the last own message. */
  onEditLast(): void;
  /** The edit was cancelled or saved. */
  onEditEnd(): void;
  inputRef?: Ref<HTMLTextAreaElement>;
  /** The encryption statement, where the concept writes it (`ChatSecurityNote`); null for none. */
  securityNote: ChatSecurityWording | null;
}

/**
 * The channel composer over P1E's `HubComposer` (design-system 6.50, 8.2 B
 * and C, 10.2): a multi-line input (Enter sends, Shift+Enter breaks the
 * line), the attach button over the existing Rust picker with the picked
 * files as the attachment tray (a row of cards; one the send would refuse is
 * marked, and the send waits until it is removed), the send morph, the
 * 4,000-character limit with its counter from 3,600 and the edit strip (Up in
 * an empty composer edits the last own message; Escape cancels; the draft
 * comes back afterwards). In a read-only channel the composer is replaced by
 * its strip ("You can read this channel but not post in it").
 *
 * Nothing the reader types is ever lost (MC3 finding F2): a text message
 * goes to the channel's send queue (`scopedSendQueue.ts`) and the composer
 * clears at once, never read-only and never waiting, so the next message
 * can follow straight away; the queue sends them in order and the timeline
 * shows each as a pending row until the backend confirms it. An edit and an
 * attachment send still run one at a time, and clear the composer only if
 * it still holds what was submitted. One composer serves one channel (the
 * view remounts it per channel); its draft is kept per Space and channel
 * for the session, so a channel switch or a Space round trip finds it
 * again. A result that lands while its Space is hidden still settles the
 * composer's state.
 */
export function ScopedComposer({
  spaceId,
  channelId,
  channelName,
  readOnly,
  editing,
  onEditLast,
  onEditEnd,
  inputRef,
  securityNote,
}: ScopedComposerProps) {
  const { localeTag, messages } = useI18n();
  const text = messages.scopedSpaces;
  const { effective } = useAppearance();
  const glyphs = COMPOSER_GLYPHS[effective.experience];
  const numbers = useMemo(() => new Intl.NumberFormat(localeTag), [localeTag]);
  const [value, setValue] = useState(() => scopedDraft(spaceId, channelId));
  const [sendState, setSendState] = useState<ComposerSendState>("idle");
  const [feedback, setFeedback] = useState<ComposerFeedback | null>(null);
  const [selection, setSelection] = useState<SpaceAttachmentSelection | null>(null);
  const [picking, setPicking] = useState(false);
  const [removingIndex, setRemovingIndex] = useState<number | null>(null);
  const [discarding, setDiscarding] = useState(false);
  const stash = useRef("");
  const editingId = editing?.messageId ?? null;
  const busy = sendState === "sending" || picking || removingIndex !== null || discarding;
  // The typing signals of a new message: not in a read-only channel, not while editing.
  const typing = useScopedTypingSender(spaceId, channelId, !readOnly && editing === null);

  // The draft outlives the composer (a channel switch, a Space round trip);
  // during an edit the draft is the stashed text.
  useEffect(() => {
    keepDraft(spaceId, channelId, editingId === null ? value : stash.current);
  }, [channelId, editingId, spaceId, value]);

  useEffect(() => {
    if (TRACE_LATENCY) installDroppedInputTrace();
  }, []);

  // Entering an edit stashes the draft and loads the message's text;
  // leaving it brings the draft back. A refetch of the same message is no
  // new edit.
  const latestValue = useRef(value);
  latestValue.current = value;
  const editingRef = useRef<string | null>(null);
  useEffect(() => {
    if (editingRef.current === editingId) return;
    const wasEditing = editingRef.current !== null;
    editingRef.current = editingId;
    setFeedback(null);
    setSendState("idle");
    if (editing !== null && editing.content.kind === "available") {
      if (!wasEditing) stash.current = latestValue.current;
      setValue(editing.content.text ?? "");
    } else if (editing === null && wasEditing) {
      setValue(stash.current);
      stash.current = "";
    }
  }, [editing, editingId]);

  async function pickAttachments() {
    if (busy || readOnly) return;
    setPicking(true);
    setFeedback(null);
    const result = await pickScopedAttachments(spaceId, channelId);
    setPicking(false);
    if (result.errorCode !== null) {
      setFeedback({ tone: "danger", text: text.errorMessage(result.errorCode) });
      return;
    }
    if (result.selection !== null) setSelection(result.selection);
  }

  async function removeFile(index: number) {
    if (busy || selection === null) return;
    setRemovingIndex(index);
    setFeedback(null);
    const result = await removeScopedAttachmentFile(spaceId, channelId, selection, index);
    setRemovingIndex(null);
    setSelection(result.selection);
    if (result.errorCode !== null) setFeedback({ tone: "danger", text: text.errorMessage(result.errorCode) });
  }

  async function discardSelection() {
    if (busy || selection === null) return;
    setDiscarding(true);
    setFeedback(null);
    const result = await discardScopedAttachmentSelection(spaceId, channelId, selection);
    setDiscarding(false);
    setSelection(result.selection);
    if (result.errorCode !== null) setFeedback({ tone: "danger", text: text.errorMessage(result.errorCode) });
  }

  async function submit() {
    const submitted = value;
    const trimmed = submitted.trim();
    if (busy || readOnly) {
      if (TRACE_LATENCY) traceLatency("composer.submit", { length: trimmed.length, outcome: "ignored-busy" });
      return;
    }
    if (editing !== null) {
      if (trimmed.length === 0 || editing.content.kind !== "available") return;
      setSendState("sending");
      setFeedback(null);
      const result = await editScopedMessageAction(
        scopedSpaceQueryStore,
        spaceId,
        channelId,
        editing.createOperationId,
        trimmed,
      );
      if (!result.ok) {
        setSendState("failed");
        setFeedback({ tone: "danger", text: text.errorMessage(result.errorCode) });
        return;
      }
      setSendState("confirmed");
      // Text typed while the edit was saving stays in the edit strip, to save again.
      if (latestValue.current === submitted) onEditEnd();
      return;
    }
    if (trimmed.length === 0 && selection === null) {
      if (TRACE_LATENCY) traceLatency("composer.submit", { length: 0, outcome: "empty" });
      return;
    }
    setFeedback(null);
    const unsendable = selection?.files.some((file) => trayProblem(Number(file.sizeBytes)) !== null);
    if (unsendable === true) {
      // The tray marks the files that cannot be sent; the send would refuse the whole message.
      setFeedback({ tone: "danger", text: messages.viewer.tray.fixBeforeSending });
      return;
    }
    if (selection === null) {
      // Queued and cleared at once: the next message can follow while this one sends.
      scopedSendQueue.enqueue({ spaceId, channelId }, trimmed);
      setValue("");
      typing.stop();
      if (TRACE_LATENCY) traceLatency("composer.submit", { length: trimmed.length, outcome: "queued" });
      return;
    }
    typing.stop();
    setSendState("sending");
    const result = await sendScopedAttachmentsAction(
      scopedSpaceQueryStore,
      spaceId,
      channelId,
      trimmed.length > 0 ? trimmed : null,
      selection,
    );
    if (!result.ok) {
      setSendState("failed");
      setFeedback({ tone: "danger", text: text.sendFailed(text.errorMessage(result.errorCode)) });
      if (result.selectionGone) setSelection(null);
      return;
    }
    setSelection(null);
    setSendState("confirmed");
    // Only what was sent is cleared: text typed during the upload stays.
    setValue((current) => {
      if (TRACE_LATENCY) {
        traceLatency("composer.clear", { clearedLength: current.length, submittedLength: submitted.length });
      }
      return current === submitted ? "" : current;
    });
  }

  const context: ComposerContext | null =
    editing === null
      ? null
      : {
          title: text.editingMessage,
          excerpt: editing.content.kind === "available" ? (editing.content.text ?? "") : "",
          hint: (
            <>
              <HubKbd keys={[text.keyEscape]} /> {text.editHintCancel} <HubKbd keys={[text.keyEnter]} />{" "}
              {text.editHintSave}
            </>
          ),
          cancelLabel: text.cancelEdit,
          onCancel: onEditEnd,
          unavailable: editing.content.kind === "available" ? null : text.editedMessageDeleted,
        };

  if (readOnly) {
    return (
      <div data-scope="space-composer" data-part="root" data-read-only="">
        <p data-scope="space-composer" data-part="read-only" data-type="caption" role="status">
          {text.readOnlyChannelNote}
        </p>
      </div>
    );
  }

  return (
    // Leaving the text box (or the window) ends the typing signal.
    <div data-scope="space-composer" data-part="root" onBlur={() => typing.stop()}>
      {/* The typing line, in the room the concept keeps for it; its end holds Night's statement. */}
      <div data-scope="space-composer" data-part="typing">
        <ScopedTypingLine spaceId={spaceId} channelId={channelId} />
        {securityNote !== null && <ChatSecurityNote wording={securityNote} placement="band" />}
      </div>
      <HubComposer
        value={value}
        onValueChange={(next) => {
          setValue(next);
          typing.input(next);
          if (sendState === "failed" || sendState === "confirmed") setSendState("idle");
        }}
        onSubmit={() => void submit()}
        sendState={sendState}
        readOnly={false}
        feedback={feedback}
        context={context}
        attachments={
          selection === null ? null : (
            <AttachmentTray
              files={selection.files.map((file) => ({
                fileName: file.fileName,
                sizeBytes: Number(file.sizeBytes),
              }))}
              disabled={busy}
              removingIndex={removingIndex}
              clearing={discarding}
              onRemove={(index) => void removeFile(index)}
              onClear={() => void discardSelection()}
            />
          )
        }
        onAttach={editing !== null ? undefined : () => void pickAttachments()}
        attachBusy={picking}
        maxLength={SCOPED_MESSAGE_MAX_LENGTH}
        counter={{ showFrom: COUNTER_FROM }}
        placeholder={text.composerPlaceholder(channelName)}
        label={text.composerLabel(channelName)}
        onEditLast={editing === null && selection === null ? onEditLast : undefined}
        hint={
          <>
            {securityNote !== null && <ChatSecurityNote wording={securityNote} placement="footer" />}
            <span data-scope="space-composer" data-part="enter-hint">
              {text.enterToSend}
            </span>
          </>
        }
        inputRef={inputRef}
        attachIcon={glyphs?.attach}
        sendIcon={glyphs?.send}
        labels={{
          send: text.send,
          saveEdit: text.saveEdit,
          sending: text.sending,
          sent: text.sent,
          retry: text.retry,
          attach: text.attachFiles,
          counter: (count, max) => text.counter(numbers.format(count), numbers.format(max)),
        }}
      />
      {securityNote !== null && <ChatSecurityNote wording={securityNote} placement="bar" />}
    </div>
  );
}
