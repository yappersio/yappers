import { useEffect, useMemo, useRef, useState } from "react";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

import { commandErrorCode, sendDirectGif, sendDirectSticker } from "../../bridge/backend";
import { loadSelectionAttachmentImage } from "../../shared/ui/viewer/attachmentImageLoader";
import { logoComposerInput } from "../../shared/ui/brand/logoMotionSignals";

import { useI18n } from "../../i18n/I18nProvider";
import { COMPOSER_GLYPHS } from "../scopedSpaces/ScopedComposer";
import { useAppearance } from "../../shared/theme/useAppearance";
import { HubComposer, type ComposerFeedback } from "../../shared/ui/composite/HubComposer";
import { insertDroppedText } from "../../shared/ui/composite/composerDropModel";
import { counterView } from "../../shared/ui/composite/sendMorphModel";
import { AttachmentTray } from "../../shared/ui/viewer/AttachmentTray";
import { TRACE_LATENCY, traceLatency } from "../../shared/trace/latencyTrace";
import {
  addDroppedBrowserFiles,
  addDroppedFiles,
  addPastedFiles,
  browserFileSource,
  type AddOutcome,
  type FileAdder,
  type PastedSource,
} from "../composer/composerFiles";
import { DropOverlay } from "../composer/DropOverlay";
import { ExpressionPicker, type PickedGif } from "../expressions/ExpressionPicker";
import type { PickedSticker } from "../expressions/StickerTab";
import type { MentionCandidate } from "../composer/mentionModel";
import { insertText } from "../composer/pasteModel";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { toast } from "../../shared/ui/overlay/toast";
import { composerReplies } from "../composer/replyStore";
import { currentSelection, useDraftEditor } from "../composer/useDraftEditor";
import { useComposerPaste } from "../composer/useComposerPaste";
import { useFileDrop } from "../composer/useFileDrop";
import { useMentionSuggest } from "../composer/useMentionSuggest";
import { useReplyStrip } from "../composer/useReplyStrip";
import { holdsSentDraft } from "../composer/sentDraft";
import { directSendKey, directSendQueue, sendDirectFiles } from "./directSendQueue";
import { askAboutUnstrippedAttachments } from "../composer/unstrippedAttachments";
import type { WebxdcDraftTarget } from "../../bridge/webxdcBridge";
import { useLinkPreviewPrepare } from "../messageBody/useLinkPreviewPrepare";
import { useWebxdcStore } from "../webxdc/webxdcStore";
import { YappsButton } from "../webxdc/YappsButton";
import {
  drainWebxdcDraft,
  mergeWebxdcDraftText,
  peekWebxdcDraft,
  subscribeWebxdcDrafts,
} from "../webxdc/webxdcDraft";
import { attachDiagnostics, isSendDiagnostics } from "../composer/sendDiagnostics";
import { isPerfDiagnostics, startPerfDiagnostics, usePerfReportDelivery } from "../composer/perfDiagnostics";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { dmTray, dmTrayKey, useDmTray } from "./dmTrayStore";
import { DmTypingLine } from "./DmTypingLine";
import { dmComposerLimit, encodeMessageDraft } from "./messagesModel";
import { useDmTypingSender } from "./useDmTypingSender";
import { useDmPoke } from "./useDmPoke";
import {
  isPokeCommand,
  pokeCooldownSeconds,
  pokeReasonMessage,
} from "./pokeModel";
import { PollCreateDialog, type NewPoll } from "../messageBody/PollCreateDialog";
import { sendDirectPoll } from "../../bridge/backend";
import { appLockCovers } from "../lock/appLockStore";

import { dmDrafts, keepDmDraft, clearDmDraft, discardDmDraft } from "./dmDrafts";

/**
 * The direct-message composer over P1E's `HubComposer` (design-system
 * 6.50, 10.9): the character counter from 3,600 of 4,000 in the reserved
 * footer, the too-large note in the feedback strip. Nothing the reader types is
 * ever lost (MC3 finding F2): a message goes to the conversation's send
 * queue (`directSendQueue.ts`) and the composer clears at once, never
 * read-only and never waiting; the queue sends in order, and the timeline
 * shows each message as a pending row (with Retry and Discard when it
 * failed) until the conversation holds it. The draft is kept per
 * conversation for the session. It sits in the Space composer's wrapper
 * (`space-composer`), so each look places and dresses it exactly as its
 * channel's.
 *
 * The attach button (test round 1, T29h) opens the native picker over the
 * conversation's tray (`dmTrayStore.ts`, which any other way of adding files
 * shares): the picked files show as the attachment tray, a file the send
 * would refuse is marked, and the caption is also bounded at 16,384 bytes
 * (`dmComposerLimit`): Send stays off for a caption the send would refuse,
 * before sending. Selections are session-only, so files and caption stay in
 * the composer until the native send accepts them. A failed earlier send
 * must be retried or discarded before these files can go out.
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
  const { locale, localeTag, messages } = useI18n();
  const text = messages.messages;
  const files = messages.dmFiles;
  // "Add app" (note 33, S4) where this platform can run mini apps.
  const appsAvailable = useWebxdcStore((state) => state.available === true);
  const composerText = messages.composer;
  const { effective } = useAppearance();
  const glyphs = COMPOSER_GLYPHS[effective.experience];
  const numbers = useMemo(() => new Intl.NumberFormat(localeTag), [localeTag]);
  const key = directSendKey(accountId, peerAccountId);
  const target = useMemo(() => ({ accountId, peerAccountId }), [accountId, peerAccountId]);
  const appDraftTarget = useMemo<WebxdcDraftTarget>(
    () => ({ kind: "dm", peerAccountId }),
    [peerAccountId],
  );
  const openingAppDraft = peekWebxdcDraft(appDraftTarget);
  const openingAppDraftApplied = useRef(openingAppDraft);
  const tray = useDmTray(target);
  const [pollOpen, setPollOpen] = useState(false);
  const [pollBusy, setPollBusy] = useState(false);
  const showPollFailure = (code: string | null) =>
    toast.show({
      tone: "danger",
      title: messages.scopedSpaces.pollCreateFailed,
      description: messages.scopedSpaces.errorMessage(code),
    });
  const [draft, setDraftValue] = useState(() =>
    mergeWebxdcDraftText(dmDrafts.get(key)?.value ?? "", openingAppDraft?.text ?? ""),
  );
  const [draftKey, setDraftKey] = useState(key);
  // A note of this composer's own (the files the send would refuse), until the files change.
  const [notice, setNotice] = useState<string | null>(null);
  // FE-02: a text message is being kept on this device; another submit waits for it.
  const keeping = useRef(false);
  // The question about a file's metadata is open; another submit waits for it.
  const asking = useRef(false);
  const confirm = useConfirm();
  const currentKey = useRef(key);
  currentKey.current = key;
  function setDraft(value: string) {
    keepDmDraft(key, value);
    setDraftValue(value);
  }
  /**
   * Clears the sent draft. `submitted` is the text that went: a field that still holds it (up to
   * the outer whitespace a keyboard may add after Enter) clears even when the kept draft's version
   * moved on, so a sent message never stays in the box. Text typed beyond it stays.
   */
  function clearSubmitted(generation: number | undefined, submitted?: string) {
    const cleared = clearDmDraft(key, generation);
    const stillHeld = submitted !== undefined && holdsSentDraft(submitted, latestDraft.current);
    if (!cleared && stillHeld) discardDmDraft(key);
    if ((cleared || stillHeld) && currentKey.current === key) setDraftValue("");
  }
  // Another conversation brings its own draft back.
  if (draftKey !== key) {
    const pending = peekWebxdcDraft(appDraftTarget);
    openingAppDraftApplied.current = pending;
    setDraftKey(key);
    setDraftValue(mergeWebxdcDraftText(dmDrafts.get(key)?.value ?? "", pending?.text ?? ""));
    setNotice(null);
  }
  useEffect(() => setNotice(null), [tray.selection]);
  // A Yapp's sendToChat draft lands here: its text after what the reader typed,
  // and its file as the tray's selection. The reader still decides to send.
  useEffect(() => {
    const apply = () => {
      for (
        let incoming = drainWebxdcDraft(appDraftTarget);
        incoming !== null;
        incoming = drainWebxdcDraft(appDraftTarget)
      ) {
        if (incoming.text.length > 0 && incoming !== openingAppDraftApplied.current) {
          setDraftValue((current) => {
            const next = mergeWebxdcDraftText(current, incoming.text);
            keepDmDraft(key, next);
            return next;
          });
        }
        if (incoming.selection !== null) dmTray.adoptExternal(target, incoming.selection);
      }
    };
    apply();
    return subscribeWebxdcDrafts(apply);
  }, [appDraftTarget, key, target]);

  const input = useRef<HTMLTextAreaElement | null>(null);
  const root = useRef<HTMLDivElement | null>(null);
  const latestDraft = useRef(draft);
  latestDraft.current = draft;
  const onLinkPaste = useLinkPreviewPrepare(draft);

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
  const poke = useDmPoke(accountId, peerAccountId);
  const pokeText = text.pokes;
  function pokeReason(): string | null {
    return pokeReasonMessage(pokeText, poke.gate, peerName, poke.cooldownMs);
  }

  // Changes to the draft that are not typing: a picked name, an emoji, a paste kept as text.
  const followRef = useRef<(next: string) => void>(() => undefined);
  const edit = useDraftEditor(input, setDraft, (next) => {
    followRef.current(next);
    typing.input(next);
  });
  const mention = useMentionSuggest({ enabled: true, value: draft, inputRef: input, candidates, edit, contextKey: key });
  followRef.current = mention.follow;

  const withFiles = tray.selection !== null;
  // Characters, as in Spaces; a caption has the send's byte bound too. Send, the paste and the
  // note below all judge the draft as `HubComposer` does.
  const { maxLength: limit, counter } = dmComposerLimit(withFiles);
  const limitLabel = composerText.limitCharacters(numbers.format(limit));
  const tooLarge = counterView(draft, limit, counter).over;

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
  usePerfReportDelivery(key, addFiles);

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

  // A text dropped on the composer goes into the draft at its caret (or at the end), never out.
  // The app lock and a locked chat have no input to write into.
  function dropText(text: string, start: number, end: number) {
    if (appLockCovers()) return;
    const inserted = insertDroppedText(latestDraft.current, text, start, end, limit);
    if (inserted === null) return;
    logoComposerInput();
    edit(inserted.value, inserted.caret);
  }

  // Files dropped on the conversation, its timeline or its composer, land in the tray.
  const drop = useFileDrop({
    zone: () => root.current?.closest<HTMLElement>("[data-chat-surface]") ?? root.current,
    onDrop: (files) => {
      if (appLockCovers()) return;
      void addDroppedBrowserFiles(files, adder).then(report);
    },
    onDropPaths: (paths) => {
      if (appLockCovers()) return;
      void addDroppedFiles(paths, adder).then(report);
    },
  });

  function sendGif(gif: PickedGif) {
    const replyTo = strip.reply?.targetId ?? null;
    strip.clear();
    void sendDirectGif(peerAccountId, gif, replyTo).catch((error) => {
      toast.show({
        tone: "danger",
        title: commandErrorMessage(locale, commandErrorCode(error)),
        owner: "expressions",
      });
    });
  }

  // Review M4: a personal sticker picked in a DM is sent as its own DM.
  function sendSticker(sticker: PickedSticker) {
    if (sticker.kind !== "personal") return;
    const replyTo = strip.reply?.targetId ?? null;
    strip.clear();
    void sendDirectSticker(peerAccountId, sticker.stickerId, sticker.title, replyTo, sticker.packId ?? null).catch((error) => {
      toast.show({
        tone: "danger",
        title: commandErrorMessage(locale, commandErrorCode(error)),
        owner: "expressions",
      });
    });
  }

  function insertEmoji(emoji: string) {
    const { start, end } = currentSelection(input.current, latestDraft.current);
    const inserted = insertText(latestDraft.current, emoji, start, end);
    edit(inserted.value, inserted.caret);
  }

  function submit() {
    const generation = dmDrafts.get(key)?.generation;
    if (!withFiles && isPokeCommand(draft)) {
      const blocked = pokeReason();
      if (blocked !== null) {
        setNotice(blocked);
        clearSubmitted(generation);
        typing.stop();
        return;
      }
      setNotice(null);
      clearSubmitted(generation);
      typing.stop();
      void poke.send().then((outcome) => {
        if (currentKey.current !== key || outcome === "written") return;
        setNotice(
          outcome === "peer_does_not_accept"
            ? pokeText.peerOff(peerName)
            : outcome === "cooldown"
              ? pokeText.wait(pokeCooldownSeconds(poke.cooldownMs))
              : outcome === "no_live_connection"
                ? pokeText.offline
                : pokeText.unavailable,
        );
      });
      return;
    }
    if (isSendDiagnostics(draft)) {
      if (asking.current) return;
      asking.current = true;
      void attachDiagnostics(confirm, composerText.sendDiagnostics, messages.diagnostics.saveLogsFailed,
        locale, addFiles)
        .then((outcome) => { if (outcome !== "cancelled" && outcome.kind === "added") clearSubmitted(generation); })
        .finally(() => { asking.current = false; });
      return;
    }
    if (isPerfDiagnostics(draft)) {
      if (asking.current) return;
      asking.current = true;
      void startPerfDiagnostics(confirm, composerText.perfDiagnostics, messages.common.fileFilters.text, key, () => clearSubmitted(generation))
        .finally(() => { asking.current = false; });
      return;
    }
    // The answer this message carries; the strip closes with the send.
    const answered = reply === null ? {} : { replyTo: reply };
    if (withFiles) {
      if (tooLarge || asking.current) return;
      const held = dmTray.store.getState().trays[dmTrayKey(target)]?.selection ?? null;
      const submitted = draft;
      asking.current = true;
      // A file whose details cannot be removed goes only if the sender agrees.
      void (held === null ? Promise.resolve("send" as const)
        : askAboutUnstrippedAttachments(confirm, composerText.unstrippedAttachments, { kind: "directMessage", peerAccountId }, held))
        .then((unstripped) => {
          if (unstripped === "cancel") return;
          const queue = directSendQueue.store.getState();
          if (queue.rows[key]?.some(row => queue.status[row.localId]?.state === "failed")) {
            if (currentKey.current === key) setNotice(composerText.attachmentWaiting);
            return;
          }
          return dmTray.send(target, async files => {
            if (unstripped === "sendAnyway") files = { ...files, selection: { ...files.selection, allowUnstripped: true } };
            await sendDirectFiles({ accountId, peerAccountId, files, ...answered }, submitted.trim());
            if (reply !== null) composerReplies.clear(key);
            clearSubmitted(generation);
            typing.stop();
          });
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
          clearSubmitted(generation, submitted);
          typing.stop();
          if (TRACE_LATENCY) traceLatency("composer.submit", { length: submitted.length, outcome: "queued", direct: true });
        },
        (error: unknown) => {
          if (currentKey.current === key) setNotice(text.sendFailed(commandErrorCode(error)));
        },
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
      {/* The typing line, in the room the concept keeps for it. */}
      <div data-scope="space-composer" data-part="typing"
        className="hub-has-scope hub-scope-space-composer hub-has-part hub-part-typing"
      >
        <DmTypingLine accountId={accountId} peerAccountId={peerAccountId} peerName={peerName} />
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
        sendState={tray.work?.kind === "sending" ? "sending" : "idle"}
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
        onCreatePoll={() => setPollOpen(true)}
        createPollLabel={messages.scopedSpaces.pollCreate}
        onPickedFiles={async files => { await addFiles(files.map(browserFileSource)); }}
        attachBusy={tray.work?.kind === "picking" || tray.work?.kind === "adding"}
        maxLength={limit}
        counter={counter}
        attachIcon={glyphs?.attach}
        sendIcon={glyphs?.send}
        placeholder={isMobileRuntime() ? text.mobileComposerPlaceholder : text.composerPlaceholder(peerName)}
        label={text.composerLabel(peerName)}
        inputRef={input}
        trailing={<>
          {appsAvailable && <YappsButton chat={{ kind: "dm", peerAccountId, name: peerName }} />}
          <ExpressionPicker onPickEmoji={insertEmoji} onSendGif={sendGif} onSendSticker={sendSticker} />
        </>}
        onPaste={(event) => {
          onLinkPaste(event);
          onPaste(event);
        }}
        onDropText={dropText}
        onInputKeyDown={mention.onKeyDown}
        onInputSelect={mention.onSelect}
        inputAria={mention.inputAria}
        labels={{
          send: text.send,
          saveEdit: text.send,
          sending: text.sending,
          sent: text.sent,
          retry: text.retrySend,
          attach: files.attachFiles,
          attachFiles: files.attachFiles,
          counter: (count, max) =>
            text.byteCount(numbers.format(count), numbers.format(max)),
        }}
      />
      <PollCreateDialog
        open={pollOpen}
        busy={pollBusy}
        onClose={() => { if (!pollBusy) setPollOpen(false); }}
        onCreate={async (poll: NewPoll) => {
          setPollBusy(true);
          try {
            const sent = await sendDirectPoll(
              peerAccountId,
              poll.question,
              poll.options,
              poll.multiple,
              poll.showVoters,
              poll.endsAtMs,
            );
            setPollOpen(false);
            // The message went out and its options are kept to send again
            // (on retry or the next start); say so once.
            if (sent.setupFailed) showPollFailure("poll_setup_failed");
          } catch (error) {
            showPollFailure(commandErrorCode(error));
          } finally {
            setPollBusy(false);
          }
        }}
      />
      {mention.list}
      {drop.over && drop.rect !== null && <DropOverlay rect={drop.rect} count={drop.count} />}
    </div>
  );
}
