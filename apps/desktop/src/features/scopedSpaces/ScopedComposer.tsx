import { ArrowUp, CirclePlus, Paperclip, Plus } from "lucide-react";
import type { WebxdcDraftTarget } from "../../bridge/webxdcBridge";
import { ChatComposer } from "../composer/ChatComposer";
import {
  drainWebxdcDraft,
  mergeWebxdcDraftText,
  peekWebxdcDraft,
  subscribeWebxdcDrafts,
} from "../webxdc/webxdcDraft";
import { useMergeRefs } from "@floating-ui/react";
import { appLockCovers } from "../lock/appLockStore";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { MESSAGE_COUNTER_FROM, MESSAGE_TEXT_MAX_CHARACTERS, utf8ByteLength } from "../../shared/format/textLimits";
import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode, type Ref } from "react";

import { useSpacePresence } from "../../app/shell/spacePresence";
import { loadSelectionAttachmentImage } from "../../shared/ui/viewer/attachmentImageLoader";
import type { ContactSnapshot, SpaceAttachmentSelection } from "../../bridge/backend";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import type { ScopedChannelSummary, ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { scopedCreatePoll, scopedSendGif } from "../../bridge/scopedMessagesBridge";
import { scopedSendSticker } from "../../bridge/scopedExpressionsBridge";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { toast } from "../../shared/ui/overlay/toast";
import { logoComposerInput } from "../../shared/ui/brand/logoMotionSignals";

import { useI18n } from "../../i18n/I18nProvider";
import type { ExperienceId } from "../../shared/theme/experiences";
import { useAppearance } from "../../shared/theme/useAppearance";
import type { ComposerContext, ComposerFeedback, ComposerSendState } from "../../shared/ui/composite/HubComposer";
import { insertDroppedText } from "../../shared/ui/composite/composerDropModel";
import type { ComposerCounter } from "../../shared/ui/composite/sendMorphModel";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { useCompositionCut } from "../composer/compositionCut";
import { SEND_DISCARD_FAILED } from "../../state/sendQueue";
import { textSends } from "../composer/textSend";
import { conversationDrafts, createConversationDrafts, freeDraft } from "../composer/conversationDrafts";
import { offerUnreadableSendsRecovery } from "../composer/unreadableSends";
import { askAboutUnstrippedAttachments } from "../composer/unstrippedAttachments";
import { PollCreateDialog, type NewPoll } from "../messageBody/PollCreateDialog";
import { isPerfDiagnostics, startPerfDiagnostics, usePerfReportDelivery } from "../composer/perfDiagnostics";
import { HubKbd } from "../../shared/ui/primitive/HubKbd";
import { AttachmentTray } from "../../shared/ui/viewer/AttachmentTray";
import { trayProblem } from "../../shared/ui/viewer/trayModel";
import { installDroppedInputTrace, TRACE_LATENCY, traceLatency } from "../../shared/trace/latencyTrace";
import {
  addPastedFiles,
  browserFileSource,
  type Adopt,
  type AddOutcome,
  type FileAdder,
  type PastedSource,
} from "../composer/composerFiles";
import { DropOverlay } from "../composer/DropOverlay";
import { ExpressionPicker, type PickedGif } from "../expressions/ExpressionPicker";
import type { PickedSticker } from "../expressions/StickerTab";
import { mentionCandidates } from "../composer/mentionModel";
import { channelCandidates } from "../composer/channelModel";
import { adjustReferences, referencesForSend } from "../composer/referenceModel";
import { insertText } from "../composer/pasteModel";
import { composerReplies } from "../composer/replyStore";
import { currentSelection, useDraftEditor } from "../composer/useDraftEditor";
import { useComposerPaste } from "../composer/useComposerPaste";
import { useDropImport } from "../composer/useDropImport";
import { useFileDrop } from "../composer/useFileDrop";
import { pickedMentions, useMentionSuggest } from "../composer/useMentionSuggest";
import { useReplyStrip } from "../composer/useReplyStrip";
import { OnboardingPendingBar } from "./onboarding/OnboardingPendingBar";

import {
  discardScopedAttachmentSelection,
  isScopedAttachmentSelectionAbsent,
  pickScopedAttachments,
  removeScopedAttachmentFile,
  sendScopedAttachmentsAction,
} from "./scopedAttachmentActions";
import { scopedChannelSource, scopedSendKey } from "./scopedSendQueue";
import { redactReferences, redactedFileText } from "./sendRedaction";
import { scopedTextSendFlow } from "./scopedTextSend";
import { editScopedMessageAction } from "./scopedSpaceActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { scopedAuthor, scopedMemberNames, type ScopedAuthorNaming } from "./scopedTimelineAdapter";
import { ScopedTypingLine } from "./ScopedTypingLine";
import { useScopedSendPacing } from "./useScopedSendPacing";
import { useScopedTypingSender } from "./useScopedTypingSender";
import { useWordFilterGate } from "./useWordFilterGate";
import { threadScopeId } from "./threads/threadModel";
import { BotCommandDialog } from "./botCommands/BotCommandDialog";
import type { SlashBot, SlashItem } from "./botCommands/botCommandModel";
import { runnable } from "./botCommands/botCommandModel";
import { useBotCommands } from "./botCommands/botCommandsStore";
import { useSlashCommands } from "./botCommands/useSlashCommands";
import { scopedSendBotCommand } from "../../bridge/scopedBotCommandsBridge";
import { scopedRolesKey } from "./scopedSpaceQueryRuntime";
import { useStore } from "zustand";
import { composerPaceLine, newcomerBlock, newcomerLeftParts, paceLocksComposer } from "./scopedPacingModel";

/** The channel message limit in characters (design-system 10.2); the counter shows from 3,600. */
export const SCOPED_MESSAGE_MAX_LENGTH = MESSAGE_TEXT_MAX_CHARACTERS;
/**
 * A channel message's text, an edit's or a caption's too, in UTF-8 bytes
 * (`hub_core::channel_message_payload::CHANNEL_MESSAGE_TEXT_BYTES`): emoji can pass this before
 * 4,000 characters, and the send refuses the text then, so Send waits for it as well.
 */
export const SCOPED_MESSAGE_MAX_BYTES = 16_000;
const COUNTER: ComposerCounter = { showFrom: MESSAGE_COUNTER_FROM, maxBytes: SCOPED_MESSAGE_MAX_BYTES };

/** Activity pauses effects without removing state. Each visible lifetime owns its async work. */
export function createScopedComposerLifetime() {
  let active = false;
  let revision = 0;
  return {
    resume() { active = true; },
    pause() { active = false; revision += 1; },
    capture() { return revision; },
    current(captured: number) { return active && captured === revision; },
  };
}

/** A native picker can settle after the composer left, including a hide and re-show. */
export async function pickScopedComposerAttachments(
  spaceId: string,
  channelId: string,
  isCurrent: () => boolean,
) {
  const result = await pickScopedAttachments(spaceId, channelId);
  if (isCurrent()) return result;
  if (result.selection !== null) {
    await discardScopedAttachmentSelection(spaceId, channelId, result.selection);
  }
  return null;
}

/** Clear the held tray before releasing it, so Activity cannot offer the same selection again. */
export function releaseScopedComposerSelection(
  spaceId: string,
  channelId: string,
  held: { current: SpaceAttachmentSelection | null },
) {
  const selection = held.current;
  held.current = null;
  if (selection !== null) void discardScopedAttachmentSelection(spaceId, channelId, selection);
}

/** Own the result before scheduling a render, so immediate cleanup can release it. */
/** The key a channel's or thread's draft and sends go by (`composer/conversationDrafts.ts`, `textSend.ts`). */
export function scopedDraftKey(spaceId: string, scopeId: string): string {
  return `space:${spaceId}:${scopeId}`;
}

/** The edit field's own draft, in the composer's edit drafts. */
const EDIT_DRAFT = "edit";

export function setScopedComposerSelection(
  held: { current: SpaceAttachmentSelection | null },
  selection: SpaceAttachmentSelection | null,
  publish: (selection: SpaceAttachmentSelection | null) => void,
) {
  held.current = selection;
  publish(selection);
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
  /** The reader's account: who "You" is, and whose friends' names people are mentioned by. */
  accountId: string;
  spaceId: string;
  channelId: string;
  channelName: string;
  /** The Space's text channels the reader can see: typing "#" offers them (#220). */
  channels?: readonly ScopedChannelSummary[];
  placeholder?: string;
  readOnly: boolean;
  /** The reader holds `attach_files` in this channel: the attach control, paste and drop of files. */
  canAttach: boolean;
  /** The reader may create a poll here: the plus opens Attach files / Create poll. */
  canPoll: boolean;
  /** The reader holds `manage_expressions` in this Space: pack management. */
  canManageExpressions?: boolean;
  /** The reader holds `manage_channels` in this Space: may enable the pack. */
  canManageChannels?: boolean;
  /** The Space's members once loaded: who an @mention offers. */
  members: readonly ScopedSpaceMember[] | null;
  contacts: readonly ContactSnapshot[];
  /** The reader's own profile name, when set. */
  localName: string | null;
  /** The reader's own message being edited in this composer (the edit strip), or null. */
  editing: ScopedMessage | null;
  /**
   * The thread this composer writes into (its anchor): every send names it, its draft and reply
   * are the thread's own, and its sends queue under the thread. Absent in the
   * channel's own composer.
   */
  thread?: string;
  /** Up in an empty composer: edit the last own message. */
  onEditLast(): void;
  /** The edit was cancelled or saved. */
  onEditEnd(): void;
  inputRef?: Ref<HTMLTextAreaElement>;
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
 * its strip ("You can read this channel but not post in it"). Without
 * `attach_files` in the channel (`canAttach`) it has no attach button, a
 * dropped or pasted file says so, and a long paste stays text.
 *
 * Nothing the reader types is ever lost (MC3 finding F2, the send queue's
 * invariants in `state/sendQueue.ts`): Enter locks the text in the channel's
 * draft until this device keeps it, then it leaves the composer and goes to
 * the channel's send queue (`scopedSendQueue.ts`); the composer is never
 * read-only, so the next message can follow straight away after it, and the
 * queue sends them in order while the timeline shows each as a pending row
 * until the backend confirms it. An edit and an attachment send still run one
 * at a time, and clear the composer only if it still holds what was
 * submitted. The draft is the conversation's own for the session
 * (`composer/conversationDrafts.ts`), so a channel switch, a remount or a
 * Space round trip finds it again. A result that lands while its Space is hidden still settles the
 * composer's state.
 *
 * Test round 1, wave 4 (the composer lane): a message's Reply action begins
 * an answer (`composer/replyStore.ts`): the "Replying to ..." strip shows above
 * the input until it is sent or cancelled, and both kinds of send carry it. An
 * "@" and letters open the list of the Space's members (online first) to
 * mention. A picture or file pasted, or files dropped on the channel, join the
 * tray (a copy of pasted bytes is staged by the desktop, see
 * `composerAttachmentsBridge.ts`); a paste that takes the draft over 2,000
 * characters offers to send it as message.txt. The emoji button opens the
 * picker. A reply asked for during an edit ends the edit first, asking if it
 * holds changes. The selection the tray holds is let go of again when the
 * composer goes.
 *
 * P-MODERATION-SCALE: a new message waits out the rate limit, the channel's
 * slow mode and the new-member wait (`useScopedSendPacing`): the composer says
 * how long is left, counting down, and sends nothing meanwhile; during the
 * new-member wait it takes no text at all. An edit is not paced.
 */
export function ScopedComposer({
  accountId,
  spaceId,
  channelId,
  channelName,
  channels = [],
  placeholder,
  readOnly,
  canAttach,
  canPoll,
  canManageExpressions = false,
  canManageChannels = false,
  members,
  contacts,
  localName,
  editing,
  thread,
  onEditLast,
  onEditEnd,
  inputRef,
}: ScopedComposerProps) {
  const { locale, localeTag, messages } = useI18n();
  const text = messages.scopedSpaces;
  const composerText = messages.composer;
  const { effective } = useAppearance();
  const glyphs = COMPOSER_GLYPHS[effective.experience];
  const numbers = useMemo(() => new Intl.NumberFormat(localeTag), [localeTag]);
  const confirm = useConfirm();
  // A thread's draft, reply and app draft are its own, apart from the channel's.
  const scopeId = thread === undefined ? channelId : threadScopeId(channelId, thread);
  const appDraftTarget = useMemo<WebxdcDraftTarget>(
    () => ({ kind: "space", spaceId, channelId: scopeId }),
    [spaceId, scopeId],
  );
  // The channel's draft is the conversation's own (`composer/conversationDrafts.ts`): this composer
  // shows it and changes it only through it, so a remount, a hidden Activity or a send settling
  // after the composer went never copies a stale draft over it. An edit has its own draft beside it
  // and never moves the channel's (G0 finding 2).
  const draftKey = scopedDraftKey(spaceId, scopeId);
  const [editDrafts] = useState(() => createConversationDrafts());
  const owner = editing === null ? conversationDrafts : editDrafts;
  const ownerKey = editing === null ? draftKey : EDIT_DRAFT;
  const shown = useSyncExternalStore(
    useCallback((listener: () => void) => owner.subscribe(ownerKey, listener), [owner, ownerKey]),
    () => owner.read(ownerKey),
    () => owner.read(ownerKey),
  );
  // A Yapp's sendToChat text not merged in yet (the effect below takes it on mount) shows already.
  const openingAppDraft = editing === null ? peekWebxdcDraft(appDraftTarget) : null;
  const editable = freeDraft(shown).text;
  const value = openingAppDraft === null ? editable : mergeWebxdcDraftText(editable, openingAppDraft.text);
  const setValue = useCallback((next: string) => owner.setFree(ownerKey, next), [owner, ownerKey]);
  const [sendState, setSendState] = useState<ComposerSendState>("idle");
  const [feedback, setFeedback] = useState<ComposerFeedback | null>(null);
  const [selection, publishSelection] = useState<SpaceAttachmentSelection | null>(null);
  const [picking, setPicking] = useState(false);
  const [adding, setAdding] = useState(false);
  const [removingIndex, setRemovingIndex] = useState<number | null>(null);
  const [discarding, setDiscarding] = useState(false);
  const [pollOpen, setPollOpen] = useState(false);
  const [pollBusy, setPollBusy] = useState(false);
  const editingId = editing?.messageId ?? null;
  const busy = sendState === "sending" || picking || adding || removingIndex !== null || discarding;
  // The typing signals of a new message: not in a read-only channel, not while editing.
  const typing = useScopedTypingSender(spaceId, channelId, !readOnly && editing === null, thread);
  const pacing = useScopedSendPacing(spaceId, channelId, !readOnly);
  const paced = editing === null ? pacing.wait : null;
  // #56: a newcomer's first day: what is locked, said before a send, and the draft checked as typed.
  const newcomer = editing === null && pacing.newcomerLeftMs !== null ? text.newcomerLeft(newcomerLeftParts(pacing.newcomerLeftMs)) : null;
  const newcomerBlocked = newcomer === null ? null : newcomerBlock(value);
  const attachAllowed = canAttach && newcomer === null;
  // Webxdc S5: "Add app" sends a file, so it needs what a file needs here (the composer itself is
  // shown only to a writer of the channel), and a platform that runs apps.
  const appsAllowed = attachAllowed && editing === null && thread === undefined;

  // What the async work below reads at the moment it lands, not as it was when it began.
  const selectionRef = useRef<SpaceAttachmentSelection | null>(null);
  const setSelection = useCallback((next: SpaceAttachmentSelection | null) => {
    setScopedComposerSelection(selectionRef, next, publishSelection);
  }, []);
  const busyRef = useRef(false);
  busyRef.current = busy;
  const working = useRef(false);
  const mounted = useRef(true);
  const lifetime = useRef(createScopedComposerLifetime()).current;
  const latest = useRef({ editing, onEditEnd });
  latest.current = { editing, onEditEnd };

  // The input, for the focus, the caret and the suggestion list; the view's own ref gets it too.
  const input = useRef<HTMLTextAreaElement | null>(null);
  const mergedInput = useMergeRefs<HTMLTextAreaElement>([input, inputRef]);
  const composition = useCompositionCut(input);
  const root = useRef<HTMLDivElement | null>(null);

  // The tray's selection is the backend's: when the composer goes (a channel switch), so does it.
  useEffect(() => {
    mounted.current = true;
    lifetime.resume();
    // Hidden Activity state survives cleanup; its backend selection does not.
    selectionRef.current = null;
    setSelection(null);
    setPicking(false);
    setAdding(false);
    setRemovingIndex(null);
    setDiscarding(false);
    return () => {
      mounted.current = false;
      lifetime.pause();
      releaseScopedComposerSelection(spaceId, channelId, selectionRef);
    };
  }, [channelId, lifetime, setSelection, spaceId]);

  // A Yapp's sendToChat draft lands here: its text after what the reader
  // typed, and its file as the tray's selection. A file that would replace
  // files the reader already picked is let go instead; the reader still sends.
  useEffect(() => {
    const apply = () => {
      for (
        let incoming = drainWebxdcDraft(appDraftTarget);
        incoming !== null;
        incoming = drainWebxdcDraft(appDraftTarget)
      ) {
        if (incoming.text.length > 0) {
          conversationDrafts.setFree(draftKey, mergeWebxdcDraftText(freeDraft(conversationDrafts.read(draftKey)).text, incoming.text));
        }
        if (incoming.selection !== null) {
          if (selectionRef.current === null) setSelection(incoming.selection);
          else void discardScopedAttachmentSelection(spaceId, channelId, incoming.selection);
        }
      }
    };
    apply();
    return subscribeWebxdcDrafts(apply);
  }, [appDraftTarget, channelId, draftKey, setSelection, spaceId]);

  useEffect(() => {
    if (TRACE_LATENCY) installDroppedInputTrace();
  }, []);

  // Entering an edit loads the message's text into the edit's own draft; leaving it shows the
  // channel's draft again, untouched. A refetch of the same message is no new edit.
  const latestValue = useRef(value);
  latestValue.current = value;
  // The Space's word filter (test round 1, T34b): looks at a text before it is sent or saved.
  const wordFilter = useWordFilterGate(spaceId, latestValue, setFeedback);
  const editingRef = useRef<string | null>(null);
  useEffect(() => {
    if (editingRef.current === editingId) return;
    const wasEditing = editingRef.current !== null;
    editingRef.current = editingId;
    setFeedback(null);
    setSendState("idle");
    editDrafts.forget(EDIT_DRAFT);
    if (editing !== null && editing.content.kind === "available") {
      editDrafts.type(EDIT_DRAFT, editing.content.text ?? "");
    } else if (editing === null && wasEditing) {
      // The edit's draft went above; the channel's shows again.
    }
  }, [editDrafts, editing, editingId]);

  // A reply (test round 1, T20): the rows of this channel offer Reply while the composer takes them.
  const replyKey = scopedSendKey(spaceId, scopeId);
  const strip = useReplyStrip({
    conversationKey: replyKey,
    takesReplies: !readOnly,
    showing: editing === null,
    inputRef: input,
  });
  const { reply } = strip;

  // A reply asked for while an edit is open ends the edit first, as Escape would, after asking if the
  // edit holds changes. One question at a time: a second reply meanwhile is answered by the same one.
  const asking = useRef(false);
  // The hidden "/perf-diags" is asking or working; another submit of it waits.
  const diagnosing = useRef(false);
  useEffect(() => {
    const open = latest.current.editing;
    if (reply === null || open === null || asking.current) return;
    const original = open.content.kind === "available" ? (open.content.text ?? "") : null;
    const changed = original !== null && latestValue.current.trim() !== original.trim();
    const finish = () => {
      latest.current.onEditEnd();
      input.current?.focus({ preventScroll: true });
    };
    if (!changed) {
      finish();
      return;
    }
    asking.current = true;
    void confirm({
      title: composerText.replyDropsEditTitle,
      description: composerText.replyDropsEditDescription,
      confirmLabel: composerText.replyDropsEditConfirm,
      tone: "danger",
      target: {
        key: `scoped-reply-over-edit:${replyKey}`,
        isCurrent: () => mounted.current && latest.current.editing !== null,
      },
    }).then((answer) => {
      asking.current = false;
      if (!mounted.current) return;
      if (answer.status === "confirmed") finish();
      else if (answer.status === "cancelled") composerReplies.clear(replyKey);
    });
    // Only a new reply asks; the edit and the wording are read as they are then.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [reply]);

  // The people an @mention offers: the members but the reader, by the names the timeline shows them by.
  const presence = useSpacePresence(accountId, spaceId);
  const naming = useMemo<ScopedAuthorNaming>(
    () => ({
      localAccountId: accountId,
      localName,
      youLabel: text.authorYou,
      contacts,
      memberNames: scopedMemberNames(members ?? []),
    }),
    [accountId, contacts, localName, members, text.authorYou],
  );
  const candidates = useMemo(() => mentionCandidates(members, naming, presence), [members, naming, presence]);
  const channelOptions = useMemo(() => channelCandidates(channels), [channels]);

  // Changes to the draft that are not typing: a picked name, an emoji, a paste kept as text.
  const followRef = useRef<(next: string) => void>(() => undefined);
  const edit = useDraftEditor(input, setValue, (next) => {
    followRef.current(next);
    typing.input(next);
  });
  const mention = useMentionSuggest({
    enabled: !readOnly,
    value,
    inputRef: input,
    candidates,
    channels: channelOptions,
    edit,
    contextKey: `${accountId}:${spaceId}:${scopeId}`,
    draft: {
      replace: (start, end, insert, add) => owner.replace(ownerKey, start, end, insert, add),
    },
  });
  followRef.current = mention.follow;

  // docs/design/bot-accounts.md, "Commands": the Space's bots and the commands they answer. A "/"
  // that opens the draft lists them; a picked command with options opens its form.
  const botMembers = useMemo(
    () => (members ?? []).filter((member) => member.automated && !member.isLocal),
    [members],
  );
  const botIds = useMemo(() => botMembers.map((member) => member.accountId), [botMembers]);
  const botEntries = useBotCommands(spaceId, readOnly ? [] : botIds);
  const slashBots = useMemo<SlashBot[]>(
    () => botMembers.flatMap((member, index) => {
      const entry = botEntries[index];
      const commands = entry?.status === "ready" ? entry.commands.filter(runnable) : [];
      return commands.length === 0 ? [] : [{
        accountId: member.accountId,
        name: scopedAuthor(member.accountId, naming).name,
        commands,
      }];
    }),
    [botEntries, botMembers, naming],
  );
  const rolesEntry = useStore(scopedSpaceQueryStore, (state) => state.entries[scopedRolesKey(spaceId)]);
  const roles = rolesEntry?.kind === "roles" ? rolesEntry.roles : null;
  const [commandForm, setCommandForm] = useState<SlashItem | null>(null);
  const runPicked = useCallback((item: SlashItem) => {
    setValue("");
    if (item.command.options.length > 0) {
      setCommandForm(item);
      return;
    }
    // A command with no options runs at once, as Discord runs one.
    void scopedSendBotCommand({
      spaceId,
      channelId,
      thread: thread ?? null,
      botAccountId: item.bot.accountId,
      name: item.command.name,
      options: [],
      text: `/${item.command.name}`,
    }).catch((error: unknown) => {
      toast.show({ tone: "danger", title: text.errorMessage(commandErrorCode(error)) });
    });
  }, [channelId, setValue, spaceId, text, thread]);
  const slash = useSlashCommands({
    enabled: !readOnly && editing === null,
    value,
    anchor: input.current,
    bots: slashBots,
    onPick: runPicked,
  });

  // Files that join the tray without the picker: a paste, a drop. One piece of tray work at a time.
  const adopt = useCallback<Adopt>(
    async (stage) => {
      if (busyRef.current || working.current) return "busy";
      working.current = true;
      setAdding(true);
      setFeedback(null);
      const revision = lifetime.capture();
      try {
        const next = await stage(selectionRef.current);
        if (next === null) return "added";
        // The composer left while the backend worked: the selection is nobody's.
        if (!lifetime.current(revision)) {
          void discardScopedAttachmentSelection(spaceId, channelId, next);
          return "added";
        }
        setSelection(next);
        return "added";
      } catch (error) {
        const code = commandErrorCode(error);
        if (lifetime.current(revision)) {
          if (isScopedAttachmentSelectionAbsent(code)) setSelection(null);
          setFeedback({ tone: "danger", text: text.errorMessage(code) });
        }
        return "failed";
      } finally {
        working.current = false;
        if (lifetime.current(revision)) setAdding(false);
      }
    },
    [channelId, lifetime, setSelection, spaceId, text],
  );
  const adder = useMemo<FileAdder>(
    () => ({
      target: { kind: "space", spaceId, channelId },
      held: () => selectionRef.current?.files.length ?? 0,
      adopt,
    }),
    [adopt, channelId, spaceId],
  );

  const preparation = useDropImport(adder, replyKey);

  /** Says how adding files went, where the tray has not said it. */
  function report(outcome: AddOutcome): AddOutcome {
    if (outcome.kind === "refused") setFeedback({ tone: "danger", text: text.errorMessage(outcome.code) });
    else if (outcome.kind === "busy") setFeedback({ tone: "danger", text: composerText.filesBusy });
    return outcome;
  }

  async function addFiles(sources: PastedSource[]): Promise<AddOutcome> {
    if (readOnly) return { kind: "busy" };
    if (!attachAllowed) {
      setFeedback({ tone: "danger", text: newcomer !== null && canAttach ? text.attachNewcomer(newcomer) : text.attachFilesNotAllowed });
      return { kind: "busy" };
    }
    if (editing !== null) {
      setFeedback({ tone: "danger", text: composerText.filesNotWhileEditing });
      return { kind: "busy" };
    }
    return report(await addPastedFiles(sources, adder));
  }
  usePerfReportDelivery(replyKey, addFiles);

  async function dropBrowserFiles(files: File[]): Promise<AddOutcome> {
    if (readOnly) return { kind: "busy" };
    if (!attachAllowed) {
      setFeedback({ tone: "danger", text: newcomer !== null && canAttach ? text.attachNewcomer(newcomer) : text.attachFilesNotAllowed });
      return { kind: "busy" };
    }
    if (editing !== null) {
      setFeedback({ tone: "danger", text: composerText.filesNotWhileEditing });
      return { kind: "busy" };
    }
    return report(await preparation.start(files));
  }

  async function dropFilePaths(paths: string[]) {
    if (appLockCovers() || readOnly) return;
    if (!attachAllowed) {
      setFeedback({ tone: "danger", text: newcomer !== null && canAttach ? text.attachNewcomer(newcomer) : text.attachFilesNotAllowed });
      return;
    }
    if (editing !== null) {
      setFeedback({ tone: "danger", text: composerText.filesNotWhileEditing });
      return;
    }
    report(await preparation.start(paths));
  }

  // A text dropped on the composer goes into the draft at its caret (or at the end), never out.
  function dropText(text: string, start: number, end: number) {
    if (appLockCovers() || readOnly) return;
    const inserted = insertDroppedText(latestValue.current, text, start, end, SCOPED_MESSAGE_MAX_LENGTH);
    if (inserted === null) return;
    logoComposerInput();
    wordFilter.typed();
    if (sendState === "failed" || sendState === "confirmed") setSendState("idle");
    edit(inserted.value, inserted.caret);
  }

  const onPaste = useComposerPaste({
    contextKey: ownerKey,
    value,
    setValue,
    edit,
    maxLength: SCOPED_MESSAGE_MAX_LENGTH,
    counter: COUNTER,
    limitLabel: composerText.limitCharacters(numbers.format(SCOPED_MESSAGE_MAX_LENGTH)),
    longText: editing === null && canAttach,
    async fileText(next, includeDraft) {
      try {
        const picks = includeDraft ? adjustReferences(value, next, freeDraft(shown).references) : [];
        return await redactedFileText(spaceId, next, picks, scopedChannelSource);
      } catch (error) {
        setFeedback({ tone: "danger", text: text.errorMessage(commandErrorCode(error)) });
        return null;
      }
    },
    addFiles,
  });

  // Files dropped on the channel, its timeline or its composer, land in the tray. A text drop on
  // the composer is the draft's; the app lock and a locked chat have no input to write into.
  const drop = useFileDrop({
    zone: () => root.current?.closest<HTMLElement>("[data-chat-surface]") ?? root.current,
    enabled: !readOnly,
    onDrop: (files) => {
      if (appLockCovers()) return;
      void dropBrowserFiles(files);
    },
    onDropPaths: (paths) => void dropFilePaths(paths),
  });

  function sendGif(gif: PickedGif) {
    const replyTo = strip.reply?.targetId ?? null;
    strip.clear();
    void scopedSendGif(spaceId, channelId, gif, replyTo, thread ?? null).catch((error) => {
      toast.show({
        tone: "danger",
        title: commandErrorMessage(locale, commandErrorCode(error)),
        owner: "expressions",
      });
    });
  }

  function sendSticker(sticker: PickedSticker) {
    const replyTo = strip.reply?.targetId ?? null;
    strip.clear();
    const outgoing =
      sticker.kind === "personal"
        ? ({ kind: "personal", stickerId: sticker.stickerId, title: sticker.title, packId: sticker.packId ?? null } as const)
        : ({ kind: "space", packItem: sticker.packItem } as const);
    void scopedSendSticker(spaceId, channelId, outgoing, replyTo, thread ?? null).catch((error) => {
      toast.show({
        tone: "danger",
        title: commandErrorMessage(locale, commandErrorCode(error)),
        owner: "expressions",
      });
    });
  }

  function insertEmoji(emoji: string) {
    const { start, end } = currentSelection(input.current, latestValue.current);
    const inserted = insertText(latestValue.current, emoji, start, end);
    edit(inserted.value, inserted.caret);
  }

  async function pickAttachments() {
    if (busy || working.current || readOnly) return;
    working.current = true;
    const revision = lifetime.capture();
    setPicking(true);
    setFeedback(null);
    const result = await pickScopedComposerAttachments(
      spaceId, channelId, () => lifetime.current(revision),
    );
    working.current = false;
    if (result === null) return;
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
    const revision = lifetime.capture();
    const result = await removeScopedAttachmentFile(spaceId, channelId, selection, index);
    if (!lifetime.current(revision)) {
      if (result.selection !== null) void discardScopedAttachmentSelection(spaceId, channelId, result.selection);
      return;
    }
    setRemovingIndex(null);
    setSelection(result.selection);
    if (result.errorCode !== null) setFeedback({ tone: "danger", text: text.errorMessage(result.errorCode) });
  }

  async function discardSelection() {
    if (busy || selection === null) return;
    setDiscarding(true);
    setFeedback(null);
    const revision = lifetime.capture();
    const result = await discardScopedAttachmentSelection(spaceId, channelId, selection);
    if (!lifetime.current(revision)) return;
    setDiscarding(false);
    setSelection(result.selection);
    if (result.errorCode !== null) setFeedback({ tone: "danger", text: text.errorMessage(result.errorCode) });
  }

  async function submit() {
    // What Enter takes: the edit's text, or the draft's text after any submission still being kept.
    const submittedDraft = freeDraft(owner.read(ownerKey));
    const submitted = submittedDraft.text;
    const trimmed = submitted.trim();
    if (busy || readOnly || (selection !== null && shown.pending.length > 0)) {
      if (TRACE_LATENCY) traceLatency("composer.submit", { length: trimmed.length, outcome: "ignored-busy" });
      return;
    }
    if (editing === null && isPerfDiagnostics(submitted)) {
      if (diagnosing.current) return;
      diagnosing.current = true;
      try {
        // The tour leaves the channel at once: the kept draft is emptied as well as the input.
        await startPerfDiagnostics(confirm, composerText.perfDiagnostics, messages.common.fileFilters.text, replyKey, () => {
          if (freeDraft(conversationDrafts.read(draftKey)).text === submitted) conversationDrafts.setFree(draftKey, "");
        });
      } finally {
        diagnosing.current = false;
      }
      return;
    }
    // #220: the channel and member spans the pickers wrote, in the trimmed text's units; the word
    // filter's check counts the people and roles they name (external findings 5, B10).
    let references = referencesForSend(submitted, trimmed, submittedDraft.references);
    // Edits and file captions bypass the durable text queue.
    if (editing !== null || selection !== null) {
      try {
        references = await redactReferences(spaceId, trimmed, references, scopedChannelSource);
      } catch (error) {
        setFeedback({ tone: "danger", text: text.errorMessage(commandErrorCode(error)) });
        return;
      }
      if (!mounted.current || latestValue.current !== submitted || latest.current.editing !== editing ||
          selectionRef.current !== selection) return;
    }
    if (editing !== null) {
      if (!(await wordFilter.passes(trimmed, submitted, references))) return;
      if (trimmed.length === 0 || editing.content.kind !== "available") return;
      setSendState("sending");
      setFeedback(null);
      const result = await editScopedMessageAction(
        scopedSpaceQueryStore,
        spaceId,
        channelId,
        editing.createOperationId,
        trimmed,
        references,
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
    // The composer already counts the wait down; nothing is sent before it ends.
    if (paced !== null) return;
    setFeedback(null);
    const unsendable = selection?.files.some((file) => trayProblem(Number(file.sizeBytes)) !== null);
    if (unsendable === true) {
      // The tray marks the files that cannot be sent; the send would refuse the whole message.
      setFeedback({ tone: "danger", text: messages.viewer.tray.fixBeforeSending });
      return;
    }
    // The answer this message carries; a reply begun while it sends is not this one's to clear.
    const answered = reply;
    if (selection === null) {
      // FE-02, G0 (send queue invariants, `state/sendQueue.ts`): Enter locks the draft's free text as
      // a submission. Its word-filter check starts now; it is kept on this device in Enter order, and
      // only then leaves the draft. A blocked or refused one is draft text again, references included.
      // An IME composing now composes the submitted text: its commit does not come back.
      composition.cut();
      const visible = lifetime.capture();
      try {
        const outcome = await textSends.send(scopedTextSendFlow({
          key: draftKey,
          spaceId,
          channelId,
          ...(thread === undefined ? {} : { thread }),
          replyTo: answered,
          judge: (checked, checkedReferences) => wordFilter.judge(checked, checkedReferences),
        }));
        if (outcome !== "sent") return;
      } catch (error) {
        const code = commandErrorCode(error);
        if (code === SEND_DISCARD_FAILED) {
          toast.show({ tone: "danger", title: composerText.discardSendFailed, owner: "composer" });
          return;
        }
        if (lifetime.current(visible)) {
          setFeedback({ tone: "danger", text: text.sendFailed(text.errorMessage(code)) });
        }
        offerUnreadableSendsRecovery(code, composerText.unreadableSends);
        return;
      }
      if (answered !== null && composerReplies.store.getState().replies[replyKey] === answered) {
        composerReplies.clear(replyKey);
      }
      pacing.noteSent();
      if (!lifetime.current(visible)) return;
      typing.stop();
      if (TRACE_LATENCY) traceLatency("composer.submit", { length: trimmed.length, outcome: "queued" });
      return;
    }
    if (!(await wordFilter.passes(trimmed, submitted, references))) return;
    // A file whose details cannot be removed goes only if the sender agrees.
    const unstripped = await askAboutUnstrippedAttachments(confirm, messages.composer.unstrippedAttachments,
      { kind: "spaceChannel", spaceId, channelId }, selection);
    if (unstripped === "cancel") return;
    const visible = lifetime.capture();
    const live = () => mounted.current && lifetime.current(visible) && selectionRef.current === selection;
    if (!live()) return;
    typing.stop();
    setSendState("sending");
    const result = await sendScopedAttachmentsAction(
      scopedSpaceQueryStore,
      spaceId,
      channelId,
      trimmed.length > 0 ? trimmed : null,
      selection,
      answered?.targetId ?? null,
      pickedMentions(references),
      references,
      unstripped === "sendAnyway",
      thread ?? null,
      live,
    );
    if (!result.ok) {
      setSendState("failed");
      setFeedback({ tone: "danger", text: text.sendFailed(text.errorMessage(result.errorCode)) });
      if (result.selectionGone) setSelection(null);
      return;
    }
    setSelection(null);
    setSendState("confirmed");
    pacing.noteSent();
    if (answered !== null && composerReplies.store.getState().replies[replyKey] === answered) {
      composerReplies.clear(replyKey);
    }
    // Only what was sent is cleared: text typed during the upload stays.
    if (TRACE_LATENCY) traceLatency("composer.clear", { submittedLength: submitted.length });
    if (freeDraft(conversationDrafts.read(draftKey)).text === submitted) conversationDrafts.setFree(draftKey, "");
  }

  const editContext: ComposerContext | null =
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
  // An edit has the strip; the reply waits behind it and comes back when the edit ends.
  const context = editContext ?? strip.context;
  // The wait a new message has, counting down where the composer gives feedback.
  const pacedFeedback: ComposerFeedback | null =
    paced === null ? null : { tone: "neutral", text: composerPaceLine(paced, localeTag, text) };
  // Over the byte bound within 4,000 characters, the counter does not say why Send is off: this does.
  const tooLarge: ComposerFeedback | null = utf8ByteLength(value) > SCOPED_MESSAGE_MAX_BYTES
    ? { tone: "danger", text: messages.messages.draftTooLarge }
    : null;

  if (paced !== null && paced.pace === "onboardingPending") {
    return <OnboardingPendingBar spaceId={spaceId} channelId={channelId} />;
  }

  if (readOnly) {
    return (
      <div data-scope="space-composer" data-part="root" data-read-only=""
        className="hub-has-scope hub-scope-space-composer hub-has-part hub-part-root"
      >
        <p data-scope="space-composer" data-part="read-only" data-type="caption" role="status"
          className="hub-has-scope hub-scope-space-composer hub-has-part hub-part-read-only"
        >
          {text.readOnlyChannelNote}
        </p>
      </div>
    );
  }

  return (
    // Leaving the text box (or the window) ends the typing signal.
    <div ref={root} data-scope="space-composer" data-part="root" onBlur={() => typing.stop()}
      className="hub-has-scope hub-scope-space-composer hub-has-part hub-part-root"
    >
      {/* The typing line, in the room the concept keeps for it. */}
      <div data-scope="space-composer" data-part="typing"
        className="hub-has-scope hub-scope-space-composer hub-has-part hub-part-typing"
      >
        <ScopedTypingLine spaceId={spaceId} channelId={channelId} thread={thread} />
      </div>
      {preparation.chip}
      <ChatComposer
        yappChat={appsAllowed ? { kind: "channel", roomId: spaceId, channelId, name: channelName } : null}
        value={value}
        onValueChange={(next) => {
          // The commit of a composition that was open when its text was sent is not input (#63).
          if (!composition.accepts()) return;
          logoComposerInput();
          setValue(next);
          typing.input(next);
          wordFilter.typed();
          mention.follow(next);
          if (sendState === "failed" || sendState === "confirmed") setSendState("idle");
        }}
        onSubmit={() => void submit()}
        sendState={sendState}
        readOnly={paced !== null && paceLocksComposer(paced.pace)}
        feedback={feedback ?? tooLarge ?? pacedFeedback}
        context={context}
        attachments={
          selection === null ? null : (
            <AttachmentTray
              files={selection.files.map((file) => ({
                fileName: file.fileName,
                sizeBytes: Number(file.sizeBytes),
              }))}
              thumbnail={{
                identity: `${selection.selectionToken}:${selection.generation}`,
                load: (index, live) => loadSelectionAttachmentImage({ fileName: selection.files[index]!.fileName, mediaType: "" },
                  { kind: "spaceChannel", spaceId, channelId }, selection, index, live),
              }}
              disabled={busy}
              removingIndex={removingIndex}
              clearing={discarding}
              onRemove={(index) => void removeFile(index)}
              onClear={() => void discardSelection()}
            />
          )
        }
        onAttach={editing !== null || !canAttach ? undefined : () => void pickAttachments()}
        onCreatePoll={canPoll && editing === null && selection === null ? () => setPollOpen(true) : undefined}
        createPollLabel={text.pollCreate}
        onPickedFiles={async files => { await addFiles(files.map(browserFileSource)); }}
        attachBusy={picking || adding}
        attachBlockedReason={newcomer !== null && canAttach ? text.attachNewcomer(newcomer) : null}
        sendBlocked={adding || newcomerBlocked !== null || (selection !== null && shown.pending.length > 0)}
        maxLength={SCOPED_MESSAGE_MAX_LENGTH}
        counter={COUNTER}
        placeholder={placeholder ?? (isMobileRuntime() ? messages.messages.mobileComposerPlaceholder : text.composerPlaceholder(channelName))}
        label={text.composerLabel(channelName)}
        onEditLast={editing === null && selection === null ? onEditLast : undefined}
        hint={
          newcomer === null && pacing.slowModeSeconds <= 0 ? undefined : (
            <>
              {newcomer !== null && (
                <span data-scope="space-composer" data-part="newcomer" role="status"
                  data-tone={newcomerBlocked !== null ? "warning" : undefined}
                  className="hub-has-scope hub-scope-space-composer hub-has-part hub-part-newcomer"
                >
                  {newcomerBlocked === "link" ? text.composerNewcomerLink(newcomer)
                    : newcomerBlocked === "mentions" ? text.composerNewcomerMentions(newcomer)
                      : text.composerNewcomer(newcomer)}
                </span>
              )}
              {pacing.slowModeSeconds > 0 && (
                <span data-scope="space-composer" data-part="slow-mode"
                  className="hub-has-scope hub-scope-space-composer hub-has-part hub-part-slow-mode"
                >
                  {text.composerSlowModeOn(text.slowModeChoice(pacing.slowModeSeconds))}
                </span>
              )}
            </>
          )
        }
        inputRef={mergedInput}
        attachIcon={glyphs?.attach}
        sendIcon={glyphs?.send}
        trailing={<ExpressionPicker onPickEmoji={insertEmoji} onSendGif={sendGif} onSendSticker={sendSticker}
          space={{ spaceId, canManageExpressions, canManageChannels }} />}
        onPaste={onPaste}
        onDropText={dropText}
        onInputKeyDown={(event) => {
          if (!slash.onKeyDown(event)) mention.onKeyDown(event);
        }}
        onInputSelect={mention.onSelect}
        inputAria={slash.open ? slash.inputAria : mention.inputAria}
        labels={{
          send: text.send,
          saveEdit: text.saveEdit,
          sending: text.sending,
          sent: text.sent,
          retry: text.retry,
          attach: text.attachFiles,
          attachFiles: text.attachFiles,
          counter: (count, max) => text.counter(numbers.format(count), numbers.format(max)),
        }}
      />
      <PollCreateDialog
        open={pollOpen}
        busy={pollBusy}
        onClose={() => { if (!pollBusy) setPollOpen(false); }}
        onCreate={async (poll: NewPoll) => {
          setPollBusy(true);
          try {
            await scopedCreatePoll(
              spaceId,
              channelId,
              poll.question,
              poll.options,
              poll.multiple,
              poll.showVoters,
              poll.endsAtMs,
            );
            setPollOpen(false);
          } catch (error) {
            toast.show({
              tone: "danger",
              title: text.pollCreateFailed,
              description: messages.scopedSpaces.errorMessage(commandErrorCode(error)),
            });
          } finally {
            setPollBusy(false);
          }
        }}
      />
      {mention.list}
      {slash.list}
      {commandForm !== null && (
        <BotCommandDialog
          open
          bot={commandForm.bot}
          command={commandForm.command}
          target={{ spaceId, channelId, thread: thread ?? null }}
          members={members}
          channels={channels}
          roles={roles}
          naming={naming}
          onClose={() => setCommandForm(null)}
        />
      )}
      {drop.over && editing === null && attachAllowed && drop.rect !== null && (
        <DropOverlay rect={drop.rect} count={drop.count} />
      )}
    </div>
  );
}
