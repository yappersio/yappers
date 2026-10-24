import { useEffect, useMemo, useRef, useState } from "react";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

import { commandErrorCode } from "../../bridge/backend";
import { DM_ATTACHMENTS_TEXT_BYTES } from "../../bridge/dmAttachmentsBridge";
import { loadSelectionAttachmentImage } from "../../shared/ui/viewer/attachmentImageLoader";
import { logoComposerInput } from "../../shared/ui/brand/logoMotionSignals";

import { useI18n } from "../../i18n/I18nProvider";
import { COMPOSER_GLYPHS } from "../scopedSpaces/ScopedComposer";
import { ChatSecurityNote, type ChatSecurityWording } from "../scopedSpaces/ChatSecurityNote";
import { useAppearance } from "../../shared/theme/useAppearance";
import { HubComposer, type ComposerFeedback } from "../../shared/ui/composite/HubComposer";
import { utf8Length, type ComposerCounter } from "../../shared/ui/composite/sendMorphModel";
import { MESSAGE_COUNTER_FROM, MESSAGE_TEXT_MAX_CHARACTERS } from "../../shared/format/textLimits";
import { AttachmentTray } from "../../shared/ui/viewer/AttachmentTray";
import { TRACE_LATENCY, traceLatency } from "../../shared/trace/latencyTrace";
import {
  addDroppedFiles,
  addPastedFiles,
  browserFileSource,
  type AddOutcome,
  type FileAdder,
  type PastedSource,
} from "../composer/composerFiles";
import { DropOverlay } from "../composer/DropOverlay";
import { EmojiPicker } from "../composer/EmojiPicker";
import type { MentionCandidate } from "../composer/mentionModel";
import { insertText } from "../composer/pasteModel";
import { composerReplies } from "../composer/replyStore";
import { currentSelection, useDraftEditor } from "../composer/useDraftEditor";
import { useComposerPaste } from "../composer/useComposerPaste";
import { useFileDrop } from "../composer/useFileDrop";
import { useMentionSuggest } from "../composer/useMentionSuggest";
import { useReplyStrip } from "../composer/useReplyStrip";
import { directSendKey, directSendQueue } from "./directSendQueue";
import { askAboutUnstrippedPhotos } from "../composer/unstrippedPhotos";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { dmTray, dmTrayKey, useDmTray } from "./dmTrayStore";
import { DmTypingLine } from "./DmTypingLine";
import { encodeMessageDraft } from "./messagesModel";
import { useDmTypingSender } from "./useDmTypingSender";

/** Drafts per conversation for this session, oldest first (bounded). */
const DRAFTS = 100;
const drafts = new Map<string, string>();

function keepDraft(key: string, value: string): void {
  drafts.delete(key);
  if (value.length === 0) return;
  drafts.set(key, value);
  if (drafts.size <= DRAFTS) return;
  const oldest = drafts.keys().next().value;
  if (oldest !== undefined) drafts.delete(oldest);
}

/**
 * The direct-message composer over P1E's `HubComposer` (design-system
 * 6.50, 10.9): the UTF-8 byte counter "n / 16,384" in the reserved footer,
 * the too-large note in the feedback strip. Nothing the reader types is
 * ever lost (MC3 finding F2): a message goes to the conversation's send
 * queue (`directSendQueue.ts`) and the composer clears at once, never
 * read-only and never waiting; the queue sends in order, and the timeline
 * shows each message as a pending row (with Retry and Discard when it
 * failed) until the conversation holds it. The draft is kept per
 * conversation for the session. It sits in the Space composer's wrapper
 * (`space-composer`), so each look places and dresses it exactly as its
 * channel's. The encryption statement sits where each look writes it (the
 * typing line, the footer hint, or beside Send): the content is end-to-end
 * encrypted to the other person's devices.
 *
 * The attach button (test round 1, T29h) opens the native picker over the
 * conversation's tray (`dmTrayStore.ts`, which any other way of adding files
 * shares): the picked files show as the attachment tray, a file the send
 * would refuse is marked, and the caption then counts against 8,192 bytes
 * instead of 16,384. Send hands the files to the same queue as a message
 * whose text is their caption (it may be empty) and the composer clears at
 * once; the pending row lists the files until the conversation holds the
 * message.
 *
 * Test round 1, wave 4 (the composer lane), as the channel's composer has
 * it: a message's Reply action begins an answer (the strip above the input
 * until it is sent or cancelled; the send carries it and its pending row
 * quotes it); "@" and letters offer the friend to mention; a picture or file
 * pasted, or files dropped on the conversation, join the tray (`dmTray.adopt`,
 * one piece of tray work at a time); a paste that takes the draft over 2,000
 * characters offers to send it as message.txt; the emoji button opens the
 * picker.
 *
 * Typing: while the reader types, the friend is told (`useDmTypingSender`,
 * until the message is sent, the box is left or cleared), and the line above
 * the box says when the friend types (`DmTypingLine`), both only while this
 * device's typing indicators are on.
 */
export function MessageComposer({
  accountId,
  peerAccountId,
  peerName,
}: {
  accountId: string;
  peerAccountId: string;
  peerName: string;
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.messages;
  const files = messages.dmFiles;
  const composerText = messages.composer;
  const { effective } = useAppearance();
  const glyphs = COMPOSER_GLYPHS[effective.experience];
  const numbers = useMemo(() => new Intl.NumberFormat(localeTag), [localeTag]);
  const securityNote = useMemo<ChatSecurityWording>(
    () => ({
      statement: text.e2eeStatement,
      abbreviation: text.e2eeAbbreviation,
      tooltip: text.composerE2eeTooltip,
      bandDetail: text.composerE2eeBandDetail,
    }),
    [text],
  );
  const key = directSendKey(accountId, peerAccountId);
  const target = useMemo(() => ({ accountId, peerAccountId }), [accountId, peerAccountId]);
  const tray = useDmTray(target);
  const [draft, setDraft] = useState(() => drafts.get(key) ?? "");
  const [draftKey, setDraftKey] = useState(key);
  // A note of this composer's own (the files the send would refuse), until the files change.
  const [notice, setNotice] = useState<string | null>(null);
  // FE-02: a text message is being kept on this device; another submit waits for it.
  const keeping = useRef(false);
  // The question about a photo's location data is open; another submit waits for it.
  const asking = useRef(false);
  const confirm = useConfirm();
  // Another conversation brings its own draft back.
  if (draftKey !== key) {
    setDraftKey(key);
    setDraft(drafts.get(key) ?? "");
    setNotice(null);
  }
  useEffect(() => keepDraft(draftKey, draft), [draft, draftKey]);
  useEffect(() => setNotice(null), [tray.selection]);

  const input = useRef<HTMLTextAreaElement | null>(null);
  const root = useRef<HTMLDivElement | null>(null);
  const latestDraft = useRef(draft);
  latestDraft.current = draft;

  // A reply (test round 1, T20): the rows of this conversation offer Reply while the composer takes them.
  const strip = useReplyStrip({ conversationKey: key, takesReplies: true, showing: true, inputRef: input });
  const { reply } = strip;

  // The friend is the only person a DM can mention.
  const candidates = useMemo<MentionCandidate[]>(
    () => [{ accountId: peerAccountId, name: peerName, online: null }],
    [peerAccountId, peerName],
  );
  // The friend is told while the reader types.
  const typing = useDmTypingSender(peerAccountId);

  // Changes to the draft that are not typing: a picked name, an emoji, a paste kept as text.
  const followRef = useRef<(next: string) => void>(() => undefined);
  const edit = useDraftEditor(input, setDraft, (next) => {
    followRef.current(next);
    typing.input(next);
  });
  const mention = useMentionSuggest({ enabled: true, value: draft, inputRef: input, candidates, edit, contextKey: key });
  followRef.current = mention.follow;

  const withFiles = tray.selection !== null;
  // A caption is bounded in bytes; a text DM in characters, as in Spaces.
  const limit = withFiles ? DM_ATTACHMENTS_TEXT_BYTES : MESSAGE_TEXT_MAX_CHARACTERS;
  const counter: ComposerCounter = withFiles ? { bytes: true } : { showFrom: MESSAGE_COUNTER_FROM };
  const limitLabel = withFiles
    ? composerText.limitBytes(numbers.format(limit))
    : composerText.limitCharacters(numbers.format(limit));
  const tooLarge = utf8Length(draft) > limit;

  // Files that join the tray without the picker: a paste, a drop.
  const adder = useMemo<FileAdder>(
    () => ({
      target: { kind: "dm", peerAccountId },
      held: () => dmTray.store.getState().trays[dmTrayKey(target)]?.selection?.files.length ?? 0,
      adopt: (stage) => dmTray.adopt(target, stage),
    }),
    [peerAccountId, target],
  );

  /** Says how adding files went, where the tray has not said it. */
  function report(outcome: AddOutcome): AddOutcome {
    if (outcome.kind === "refused") setNotice(files.errorMessage(outcome.code));
    else if (outcome.kind === "busy") setNotice(composerText.filesBusy);
    return outcome;
  }

  async function addFiles(sources: PastedSource[]): Promise<AddOutcome> {
    return report(await addPastedFiles(sources, adder));
  }

  const onPaste = useComposerPaste({
    value: draft,
    setValue: setDraft,
    edit,
    maxLength: limit,
    counter,
    limitLabel,
    longText: true,
    addFiles,
  });

  // Files dropped on the conversation, its timeline or its composer, land in the tray.
  const drop = useFileDrop({
    zone: () => root.current?.closest<HTMLElement>("[data-chat-surface]") ?? root.current,
    onDrop: (paths) => void addDroppedFiles(paths, adder).then(report),
  });

  function insertEmoji(emoji: string) {
    const { start, end } = currentSelection(input.current, latestDraft.current);
    const inserted = insertText(latestDraft.current, emoji, start, end);
    edit(inserted.value, inserted.caret);
  }

  function submit() {
    // The answer this message carries; the strip closes with the send.
    const answered = reply === null ? {} : { replyTo: reply };
    if (withFiles) {
      if (tooLarge || asking.current) return;
      const held = dmTray.store.getState().trays[dmTrayKey(target)]?.selection ?? null;
      const submitted = draft;
      asking.current = true;
      // A photo whose location data cannot be removed goes only if the sender agrees.
      void (held === null ? Promise.resolve("send" as const)
        : askAboutUnstrippedPhotos(confirm, composerText.unstrippedPhotos, { kind: "directMessage", peerAccountId }, held))
        .then((photos) => {
          if (photos === "cancel") return;
          const taken = dmTray.takeForSend(target);
          if (taken.kind === "unsendable") setNotice(messages.viewer.tray.fixBeforeSending);
          // "expired" shows through the tray's own error; "busy" is a removal that is still running.
          if (taken.kind !== "ready") return;
          const files = photos === "sendAnyway"
            ? { ...taken.files, selection: { ...taken.files.selection, allowUnstrippedPhotos: true as const } }
            : taken.files;
          // Queued and cleared at once, with the files: the next message can follow while this one is staged.
          directSendQueue.enqueue({ accountId, peerAccountId, files, ...answered }, submitted.trim());
          if (reply !== null) composerReplies.clear(key);
          // Only what was sent is cleared: text typed while the question was open stays.
          setDraft((current) => (current === submitted ? "" : current));
          typing.stop();
          if (TRACE_LATENCY) traceLatency("composer.submit", { length: submitted.length, outcome: "queued", direct: true, files: true });
        })
        .finally(() => { asking.current = false; });
      return;
    }
    if (encodeMessageDraft(draft).kind === "invalid") return;
    // FE-02: kept on this device first, then queued; the draft clears once the message is kept, so a
    // quit or a crash never loses it. The next message can follow while this one sends.
    if (keeping.current) return;
    keeping.current = true;
    const submitted = draft;
    const answeredReply = reply;
    void directSendQueue
      .submit({ accountId, peerAccountId, ...answered }, submitted)
      .then(
        () => {
          if (answeredReply !== null && composerReplies.store.getState().replies[key] === answeredReply) {
            composerReplies.clear(key);
          }
          // Only what was sent is cleared: text typed meanwhile stays, and so does another draft.
          if (latestDraft.current === submitted) setDraft("");
          if (drafts.get(key) === submitted) keepDraft(key, "");
          typing.stop();
          if (TRACE_LATENCY) traceLatency("composer.submit", { length: submitted.length, outcome: "queued", direct: true });
        },
        (error: unknown) => setNotice(text.sendFailed(commandErrorCode(error))),
      )
      .finally(() => {
        keeping.current = false;
      });
  }

  const feedback: ComposerFeedback | null = tooLarge
    ? { tone: "danger", text: withFiles ? files.captionTooLarge : text.draftTooLarge }
    : notice !== null
      ? { tone: "danger", text: notice }
      : tray.errorCode !== null
        ? { tone: "danger", text: files.errorMessage(tray.errorCode) }
        : null;

  return (
    // Leaving the text box (or the window) ends the typing signal.
    <div ref={root} data-scope="space-composer" data-part="root" onBlur={() => typing.stop()}
      className="hub-has-scope hub-scope-space-composer hub-has-part hub-part-root"
    >
      {/* The typing line, in the room the concept keeps for it; its end holds Night's statement. */}
      <div data-scope="space-composer" data-part="typing"
        className="hub-has-scope hub-scope-space-composer hub-has-part hub-part-typing"
      >
        <DmTypingLine accountId={accountId} peerAccountId={peerAccountId} peerName={peerName} />
        <ChatSecurityNote wording={securityNote} placement="band" />
      </div>
      <HubComposer
        value={draft}
        onValueChange={(next) => {
          logoComposerInput();
          setDraft(next);
          typing.input(next);
          mention.follow(next);
        }}
        onSubmit={submit}
        sendState="idle"
        readOnly={false}
        feedback={feedback}
        context={strip.context}
        attachments={
          tray.selection === null ? null : (
            <AttachmentTray
              files={tray.selection.files.map((file) => ({
                fileName: file.fileName,
                sizeBytes: Number(file.sizeBytes),
              }))}
              thumbnail={{
                identity: `${tray.selection.selectionToken}:${tray.selection.generation}`,
                load: (index, live) => loadSelectionAttachmentImage({ fileName: tray.selection!.files[index]!.fileName, mediaType: "" },
                  { kind: "directMessage", peerAccountId }, tray.selection!, index, live),
              }}
              disabled={tray.work !== null}
              removingIndex={tray.work?.kind === "removing" ? tray.work.index : null}
              clearing={tray.work?.kind === "clearing"}
              onRemove={(index) => void dmTray.remove(target, index)}
              onClear={() => void dmTray.clear(target)}
            />
          )
        }
        onAttach={() => void dmTray.pick(target)}
        onPickedFiles={async files => { await addFiles(files.map(browserFileSource)); }}
        attachBusy={tray.work?.kind === "picking" || tray.work?.kind === "adding"}
        maxLength={limit}
        counter={counter}
        attachIcon={glyphs?.attach}
        sendIcon={glyphs?.send}
        placeholder={isMobileRuntime() ? text.mobileComposerPlaceholder : text.composerPlaceholder(peerName)}
        label={text.composerLabel(peerName)}
        inputRef={input}
        trailing={<EmojiPicker onPick={insertEmoji} />}
        onPaste={onPaste}
        onInputKeyDown={mention.onKeyDown}
        onInputSelect={mention.onSelect}
        inputAria={mention.inputAria}
        hint={
          <>
            <ChatSecurityNote wording={securityNote} placement="footer" />
            <span data-scope="space-composer" data-part="enter-hint"
              className="hub-has-scope hub-scope-space-composer hub-has-part hub-part-enter-hint"
            >
              {text.enterToSend}
            </span>
          </>
        }
        labels={{
          send: text.send,
          saveEdit: text.send,
          sending: text.sending,
          sent: text.sent,
          retry: text.retrySend,
          attach: files.attachFiles,
          counter: (count, max) =>
            text.byteCount(numbers.format(count), numbers.format(max)),
        }}
      />
      {mention.list}
      <ChatSecurityNote wording={securityNote} placement="bar" />
      {drop.over && drop.rect !== null && <DropOverlay rect={drop.rect} count={drop.count} />}
    </div>
  );
}
