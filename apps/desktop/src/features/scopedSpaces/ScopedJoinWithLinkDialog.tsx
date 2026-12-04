import { Link2 } from "lucide-react";
import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useReducer,
  useRef,
  useState,
  useSyncExternalStore,
  type RefObject,
} from "react";
import { useNavigate } from "react-router";

import { scopedChooseJoinHistory, type ScopedJoinHistoryChoice } from "../../bridge/scopedHistoryBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { resolveShortCode } from "../../bridge/shortCodesBridge";

import { buildSpaceRoute, productLocationState } from "../../app/router/routeDescriptors";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { clampUtf8Bytes, utf8ByteLength } from "../../shared/format/textLimits";
import { NetworkLoader } from "../../shared/network/NetworkLoader";
import type { NetworkPhase } from "../../shared/network/networkPhase";
import { useNetworkPhase } from "../../shared/network/useNetworkPhase";
import { HubFormDialog, type FormSubmitResult } from "../../shared/ui/overlay/HubFormDialog";
import { HubStatusDialog } from "../../shared/ui/overlay/HubStatusDialog";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubTextArea } from "../../shared/ui/primitive/HubTextArea";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { keepShortCodeCaret } from "../shortCodes/keepShortCodeCaret";
import { MobileQrScanButton } from "../../mobile/MobileQrScanButton";
import { mobileHaptic } from "../../mobile/mobileHaptic";
import { IOSQrScanButton } from "../../shared/platform/IOSQrScanButton";
import { formatShortCodeInput, isInlineCodeError, parseInviteInput } from "../shortCodes/shortCode";

import { redeemScopedLinkAction } from "./scopedMemberActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { useInvitePreviewSession, type InvitePreviewSession } from "../messageBody/invitePreviewSession";
import { createScopedJoinPreview, joinPreviewInput, joinPreviewShowsHistory, scopedJoinPreviewIsFull, type JoinPreviewState } from "./scopedJoinPreview";
import { usePreviewAccess } from "../messageBody/linkPreviewsSettingsStore";
import { ScopedJoinPreviewView, type JoinPreviewAccess } from "./ScopedJoinPreviewView";
import { JOIN_HISTORY_DEFAULT } from "./JoinHistoryField";
import { toast } from "../../shared/ui/overlay/toast";
import { refreshScopedJoins } from "./useScopedJoinsOwner";

/** `hub_core::limits::ROOM_SCOPED_JOIN_LINK_DISPLAY_NAME_BYTES`, in UTF-8 bytes. */
const DISPLAY_NAME_MAX_BYTES = 64;
/** `hub_core::limits::ROOM_SCOPED_JOIN_LINK_NOTE_CHARS`. */
export const JOIN_NOTE_MAX_CHARS = 280;
/** `hub_core::limits::ROOM_SCOPED_JOIN_LINK_NOTE_BYTES`. */
const JOIN_NOTE_MAX_BYTES = 1_024;

/**
 * The note as it is sent (pure): line breaks kept, any other control
 * character a space, trimmed; `null` when nothing is left.
 */
export function joinNoteToSend(note: string): string | null {
  const cleaned = note.replace(/\r\n?/g, "\n").replace(/[^\P{Cc}\n]/gu, " ").trim();
  return cleaned.length > 0 ? cleaned : null;
}

/** The sent note's length in characters, as the owner's side counts them. */
export function joinNoteLength(note: string): number {
  return [...(joinNoteToSend(note) ?? "")].length;
}

/** Whether the sent note fits both of its bounds. */
export function joinNoteFits(note: string): boolean {
  const sent = joinNoteToSend(note) ?? "";
  return (
    [...sent].length <= JOIN_NOTE_MAX_CHARS &&
    new TextEncoder().encode(sent).length <= JOIN_NOTE_MAX_BYTES
  );
}

/** What the join dialog holds while it is open. */
export interface JoinDialogState {
  /** The code or link as the field shows it; it stays while a request waits, for every check. */
  link: string;
  displayName: string;
  /** The optional note to the owner, sent only with a link that asks for approval. */
  note: string;
  /** How far back this device holds the Space it joins (P-RANGED-HISTORY). */
  history: ScopedJoinHistoryChoice;
  /** The code field's own error line. */
  linkError: string | null;
}

export const JOIN_DIALOG_START: JoinDialogState = {
  link: "",
  displayName: "",
  note: "",
  history: JOIN_HISTORY_DEFAULT,
  linkError: null,
};

export type JoinDialogAction =
  | { kind: "open"; prefill: string }
  | { kind: "link"; value: string }
  | { kind: "name"; value: string }
  | { kind: "note"; value: string }
  | { kind: "history"; value: ScopedJoinHistoryChoice }
  | { kind: "linkError"; message: string };

/**
 * The dialog's steps (pure): each opening starts from the prefill; typing
 * shows a code grouped and clears its error. A request that went out closes
 * the dialog: it waits in the Spaces list (#35).
 */
export function joinDialogReducer(
  state: JoinDialogState,
  action: JoinDialogAction,
): JoinDialogState {
  switch (action.kind) {
    case "open":
      return { ...JOIN_DIALOG_START, link: formatShortCodeInput(action.prefill) };
    case "link":
      return { ...state, link: formatShortCodeInput(action.value), linkError: null };
    case "name":
      return { ...state, displayName: action.value };
    case "note":
      return { ...state, note: action.value };
    case "history":
      return { ...state, history: action.value };
    case "linkError":
      return { ...state, linkError: action.message };
  }
}

/** What one press of Join, or of Check approval, came to. */
export type JoinAttempt =
  | { kind: "joined"; spaceId: string }
  | { kind: "pending" }
  /** #165: nobody answered; the join waits on this device for a member. */
  | { kind: "queued"; spaceId: string }
  /** A failure for the code field's own line. */
  | { kind: "fieldError"; message: string }
  /** Any other failure, for the dialog's feedback line. */
  | { kind: "failed"; message: string; errorCode?: "scoped_space_full" | "scoped_rejected" };

/**
 * Whether the dialog's Join action can run for `preview` and `note` (pure).
 * Join never waits for a preview: with none asked for, one loading, one
 * that failed or could not load, any code or link that reads as one can
 * join (a code is resolved on Join itself). Only a preview's final verdict
 * holds Join back: an expired, revoked or invalid link, an invite for
 * another account, an invite-only Space, or a note too long to send.
 */
export function joinSubmitReady(preview: JoinPreviewState, note: string): boolean {
  if (preview.phase !== "ready") return joinPreviewInput(preview.input) !== null;
  const answer = preview.answer;
  if (answer === null) return false;
  switch (answer.status) {
    case "alreadyMember":
    case "unreachable":
    case "needsClick":
    case "needsUpdate":
      return true;
    case "open":
      if (answer.details?.admission === "invite_only") return false;
      return answer.details?.admission !== "approval" || joinNoteFits(note);
    case "expired":
    case "revoked":
    case "notForYou":
    case "invalid":
      return false;
  }
}

/** A redemption's or a code lookup's failure, placed where the dialog shows it. */
function joinFailure(errorCode: string, messages: MessageCatalog): JoinAttempt {
  const text = messages.scopedSpaces;
  if (errorCode === "scoped_space_full") {
    return { kind: "failed", message: text.spaceFull, errorCode: "scoped_space_full" };
  }
  if (errorCode === "scoped_rejected") {
    return { kind: "failed", message: text.errorMessage(errorCode), errorCode: "scoped_rejected" };
  }
  const message =
    errorCode === "code_wrong_kind"
      ? messages.shortCodes.wrongKindInSpaceField
      : text.errorMessage(errorCode);
  return isInlineCodeError(errorCode)
    ? { kind: "fieldError", message }
    : { kind: "failed", message };
}

/**
 * Redeems what the dialog holds. An empty field and a code's own failures
 * (malformed, not found, expired, the registry unreachable, a friend code)
 * belong to the code field; every other failure goes to the dialog. A code
 * with no preview behind it is looked up first (`resolve_short_code`, no
 * preview dial), and the join is held to the Space that lookup named
 * (R-FRIEND-1), as a preview's would be.
 */
export async function attemptScopedJoin(
  state: JoinDialogState,
  messages: MessageCatalog,
  current: () => boolean = () => true,
): Promise<JoinAttempt> {
  const text = messages.scopedSpaces;
  const link = joinPreviewInput(state.link) ?? state.link.trim();
  if (link.length === 0) return { kind: "fieldError", message: text.joinLinkRequired };
  const name = state.displayName.trim();
  const displayName = name.length > 0 ? name : null;
  const note = joinNoteToSend(state.note);
  let expectedSpaceId: string | null = null;
  const input = parseInviteInput(link);
  if (input.kind === "code") {
    try {
      const resolved = await resolveShortCode(input.code);
      if (resolved.kind === "friend") return joinFailure("code_wrong_kind", messages);
      expectedSpaceId = resolved.spaceId;
    } catch (error) {
      return joinFailure(commandErrorCode(error), messages);
    }
    if (!current()) return { kind: "failed", message: text.errorMessage("code_target_changed") };
  }
  const result = await redeemScopedLinkAction(
    scopedSpaceQueryStore, link, displayName, note, current, expectedSpaceId,
  );
  switch (result.outcome) {
    case "joined":
      return { kind: "joined", spaceId: result.spaceId };
    case "requestPending":
      return { kind: "pending" };
    case "queued":
      return { kind: "queued", spaceId: result.spaceId };
    case "error":
      return joinFailure(result.errorCode, messages);
  }
}

/**
 * "Join a Space" (design-system 10.7, md; plan slice FF1): a Space code or
 * an invite or join link (prefilled from deep links and direct-message
 * cards, never redeemed without the user's own Join) and an optional
 * display name, and, for a code or link whose preview says it asks for
 * approval, an optional note to the owner with its counter. A code shows
 * uppercased and grouped as it is typed (`formatShortCodeInput`). A joined
 * Space opens with its portal's route. A request that waits for approval
 * closes the dialog with a toast: it waits in the Spaces list (#35). An empty
 * field and a code's own failures sit in the field's own line, every other
 * error in the feedback slot. The preview is a p2p look that goes out by itself,
 * unasked and M-06-safe, once a code rests (`scopedJoinPreview.ts`), or on the reader's own Load
 * preview (`userAsked`); Join never waits for it, and
 * the preview region says what holds it back (previews off, Private mode, a
 * failure). While the network starts, the preview of a code
 * waiting for it is the look's `NetworkLoader` (C27), read again once it runs.
 * While the redemption runs, the dialog becomes the shared status stage (#184):
 * the look's large animation, one "Joining…" line and its locked actions.
 */
export function ScopedJoinWithLinkDialog({
  accountId,
  open,
  prefill,
  prefillHistory = null,
  onClose,
}: {
  accountId: string;
  open: boolean;
  /** A link to start from (a deep link or a direct-message card). */
  prefill: string;
  /** The window a direct-message invitation card chose, else the 30-day default. */
  prefillHistory?: ScopedJoinHistoryChoice | null;
  onClose(): void;
}) {
  const session = useInvitePreviewSession();
  if (!open || session?.accountId !== accountId) return null;
  return <ScopedJoinOpening key={`${session.epoch}:${prefill}`} accountId={accountId}
    prefill={prefill} prefillHistory={prefillHistory} session={session} onClose={onClose} />;
}

/** The reader's own profile name cut to what a join request carries, or empty while there is none. */
function ownProfileName(): string {
  const load = canonicalStore.getState().loadState;
  const name = load.kind === "ready" && load.snapshot.account.state === "ready"
    ? (load.snapshot.account.profile?.displayName ?? "")
    : "";
  return clampUtf8Bytes(name, DISPLAY_NAME_MAX_BYTES);
}

function ScopedJoinOpening({ accountId, prefill, prefillHistory, session, onClose }: {
  accountId: string;
  prefill: string;
  prefillHistory: ScopedJoinHistoryChoice | null;
  session: InvitePreviewSession;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const navigate = useNavigate();
  // The name starts as the reader's own profile name: the owner sees who asks.
  const [ownName] = useState(ownProfileName);
  const [state, dispatch] = useReducer(joinDialogReducer, {
    ...JOIN_DIALOG_START,
    link: formatShortCodeInput(prefill),
    displayName: ownName,
    history: prefillHistory ?? JOIN_HISTORY_DEFAULT,
  });
  // The redemption gets the shared status stage (#184) while it runs; a failure comes back to
  // the form with its message in the feedback slot, as the form dialog would have shown it.
  const [joining, setJoining] = useState(false);
  const [joinFailure, setJoinFailure] = useState<string | null>(null);
  const linkRef = useRef<HTMLTextAreaElement>(null);
  const start = formatShortCodeInput(prefill);

  const query = useMemo(() => createScopedJoinPreview(session, start), [session, start]);
  const preview = useSyncExternalStore(query.subscribe, query.getSnapshot, query.getSnapshot);
  // A typed refusal remains terminal for this input even if its one preview refresh is unreachable.
  const [refusedFull, setRefusedFull] = useState(false);
  const full = refusedFull || scopedJoinPreviewIsFull(preview);
  // Disposal runs during unmount, before a queued native response can publish effects.
  useLayoutEffect(() => {
    query.start();
    return () => query.stop();
  }, [query]);
  const close = () => { query.stop(); onClose(); };
  // A preview that failed while the network started is read again once it runs.
  const network = useNetworkPhase();
  const previewAccess = usePreviewAccess();
  // A pasted or deep-linked code is looked at on its own (unasked, M-06-safe, debounced) unless
  // previews are off or Private mode is on.
  useEffect(() => {
    query.setAuto(previewAccess === "allowed");
    return () => query.setAuto(false);
  }, [query, previewAccess]);
  const wasConnecting = useRef(network === "connecting");
  useEffect(() => {
    const was = wasConnecting.current;
    wasConnecting.current = network === "connecting";
    if (was && network !== "connecting" && query.getSnapshot().phase === "failed") {
      void query.retryLast();
    }
  }, [network, query]);
  const answer = preview.phase === "ready" ? preview.answer : null;
  // The note goes only with a request the owner decides.
  const asksApproval = preview.phase === "ready" && answer?.status === "open" &&
    answer.details?.admission === "approval";
  // A joinable Space offers the history window unless its joiners hold from
  // their grant; a chosen window is stored right before the join.
  const showHistory = joinPreviewShowsHistory(preview);
  const canSubmit = !full && joinSubmitReady(preview, state.note);

  return (
    <ScopedJoinDialogView
      scanTargetKey={`${accountId}:${session.epoch}`}
      open
      state={state}
      dirty={state.link !== start || state.displayName !== ownName || state.note !== ""}
      showNote={asksApproval}
      showHistory={showHistory}
      full={full}
      fullNoticeInFeedback={refusedFull}
      linkRef={linkRef}
      preview={preview}
      network={network}
      previewAccess={previewAccess}
      onRetry={() => void query.refresh()}
      submitDisabled={!canSubmit}
      submitLabel={answer?.status === "alreadyMember" ? messages.messageBody.invite.open : undefined}
      joining={joining}
      failure={joinFailure}
      onLinkChange={(value) => {
        setRefusedFull(false);
        query.setInput(formatShortCodeInput(value));
        dispatch({ kind: "link", value });
      }}
      onNameChange={(value) => dispatch({ kind: "name", value })}
      onNoteChange={(value) => dispatch({ kind: "note", value })}
      onHistoryChange={(value) => dispatch({ kind: "history", value })}
      onClose={close}
      onSubmit={async () => {
        const current = query.capture();
        if (!current() || !canSubmit) return;
        setJoinFailure(null);
        if (scopedJoinPreviewIsFull(query.getSnapshot())) {
          setJoinFailure(text.spaceFull);
          mobileHaptic("error");
          return;
        }
        if (answer?.status === "alreadyMember" && answer.spaceId !== null) {
          close();
          void navigate(buildSpaceRoute(answer.spaceId), { state: productLocationState(accountId) });
          return { ok: true };
        }
        // The redemption gets one status step, never an inline spinner under the form.
        setJoining(true);
        if (showHistory && answer?.spaceId != null) {
          try {
            await scopedChooseJoinHistory(answer.spaceId, state.history);
          } catch (error) {
            if (!current()) return;
            setJoining(false);
            const message = text.errorMessage(commandErrorCode(error));
            setJoinFailure(message);
            mobileHaptic("error");
            return;
          }
          if (!current()) { setJoining(false); return; }
        }
        // A code joins the very link its preview resolved and showed (R-FRIEND-1).
        const previewed = answer?.linkText ?? state.link;
        const sent = { ...state, link: previewed, note: asksApproval ? state.note : "" };
        const attempt = await attemptScopedJoin(sent, messages, current);
        if (!current()) { setJoining(false); return; }
        switch (attempt.kind) {
          case "fieldError":
            setJoining(false);
            mobileHaptic("error");
            dispatch({ kind: "linkError", message: attempt.message });
            return undefined;
          case "failed":
            if (attempt.errorCode === "scoped_space_full") {
              setRefusedFull(true);
              // Re-read once; do not retry redemption or start an approval polling loop.
              void query.refresh();
            } else if (attempt.errorCode === "scoped_rejected") {
              // A cold joiner's remote refusal has the existing generic wire code. Only
              // a refreshed count proves fullness; other refusals retain their feedback.
              void query.refresh();
            }
            setJoining(false);
            setJoinFailure(attempt.message);
            mobileHaptic("error");
            return;
          case "pending":
            // #35: the request waits in the Spaces list ("Waiting for approval"), not in this
            // dialog; the backend completes the join when it is approved.
            close();
            toast.show({ tone: "positive", title: text.joinRequestSent, description: text.joinRequestSentDetail, dedupeKey: "join-request-sent" });
            refreshScopedJoins();
            return { ok: true };
          case "queued":
            // #165: no member answered. The join waits in the Spaces list ("Waiting for a
            // member") and the backend asks again in the background.
            close();
            toast.show({ tone: "info", title: text.joinQueued, description: text.joinQueuedDetail, duration: 3_500, dedupeKey: "join-queued" });
            refreshScopedJoins();
            return { ok: true };
          case "joined":
            close();
            void navigate(buildSpaceRoute(attempt.spaceId), {
              state: productLocationState(accountId),
            });
            return { ok: true };
        }
      }}
    />
  );
}

/**
 * The join dialog as `state` shows it, presentational (the dialog holds the
 * state): the code or link field, the optional display name and, with
 * `showNote`, the optional note to the owner, and the history window.
 */
export function ScopedJoinDialogView({
  scanTargetKey = "",
  open,
  state,
  dirty,
  showNote = false,
  showHistory = false,
  full = false,
  fullNoticeInFeedback = false,
  linkRef,
  onLinkChange,
  onNameChange,
  onNoteChange,
  onHistoryChange,
  onSubmit,
  onClose,
  portal,
  preview,
  network = "ready",
  previewAccess = "allowed",
  onRetry,
  submitDisabled,
  submitLabel,
  joining = false,
  failure = null,
}: {
  scanTargetKey?: string;
  open: boolean;
  state: JoinDialogState;
  dirty: boolean;
  /** The link asks for approval: the note field shows. */
  showNote?: boolean;
  /** The link can join: the history window line shows. */
  showHistory?: boolean;
  full?: boolean;
  fullNoticeInFeedback?: boolean;
  linkRef?: RefObject<HTMLTextAreaElement | null>;
  onLinkChange(value: string): void;
  onNameChange(value: string): void;
  onNoteChange?(value: string): void;
  onHistoryChange?(value: ScopedJoinHistoryChoice): void;
  onSubmit(): Promise<FormSubmitResult>;
  onClose(): void;
  /** `false`: a static specimen (markup tests), rendered in place, not modal. */
  portal?: boolean;
  preview?: JoinPreviewState;
  /** While the network starts, a preview that waits for it (or failed for it) is the loader. */
  network?: NetworkPhase;
  /** Whether a preview may be asked for: previews off and Private mode say so instead. */
  previewAccess?: JoinPreviewAccess;
  /** Load preview and Try again: the one user-asked look. */
  onRetry?(): void;
  submitDisabled?: boolean;
  submitLabel?: string;
  /** The redemption runs: the shared status stage, one step line and a busy action. */
  joining?: boolean;
  /** A failure the form shows once the status stage steps aside. */
  failure?: string | null;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const [validatedLink, setValidatedLink] = useState<string | null>(null);
  const pasted = useRef(false);
  const malformed = validatedLink === state.link && parseInviteInput(state.link).kind === "malformed";
  if (joining) {
    return (
      <HubStatusDialog
        open={open}
        portal={portal}
        onClose={onClose}
        size="md"
        mobilePresentation="compact"
        title={text.joinWithLinkTitle}
        closeLabel={messages.common.close}
        step={text.joining}
        dismissLocked
        busy
        footer={<>
          <HubButton type="button" variant="secondary" disabled>{messages.common.cancel}</HubButton>
          <HubButton type="button" variant="primary" state="busy" icon={<Link2 aria-hidden="true" size={16} />}>
            {text.join}
          </HubButton>
        </>}
      />
    );
  }
  return (
    <HubFormDialog
      open={open}
      onClose={onClose}
      title={text.joinWithLinkTitle}
      size="md"
      initialFocus={linkRef}
      dirty={dirty}
      submitLabel={submitLabel ?? text.join}
      submitDisabled={submitDisabled}
      feedback={failure === null ? null : (
        <p data-scope="dialog" data-part="feedback-notice" data-tone="danger" role="alert"
          className="hub-has-scope hub-scope-dialog hub-has-part hub-part-feedback-notice"
        >
          {failure}
        </p>
      )}
      onSubmit={onSubmit}
      portal={portal}
    >
        <div data-scope="space-join" data-part="fields"
          className="hub-has-scope hub-scope-space-join hub-has-part hub-part-fields"
        >
          <HubField
            label={messages.shortCodes.spaceFieldLabel}
            description={messages.shortCodes.spaceFieldHint}
            error={state.linkError ?? (malformed ? text.errorMessage("code_malformed") : null)}
            required
          >
            <HubTextArea
              ref={linkRef}
              value={state.link}
              rowsMin={3}
              rowsMax={6}
              spellCheck={false}
              autoCapitalize="characters"
              onBlur={() => setValidatedLink(state.link)}
              onPaste={() => { pasted.current = true; }}
              onChange={(event) => {
                setValidatedLink(pasted.current ? formatShortCodeInput(event.target.value) : null);
                pasted.current = false;
                onLinkChange(event.target.value);
                // The reformatted code would put the caret at its end.
                keepShortCodeCaret(event.target);
              }}
            />
          </HubField>
          <MobileQrScanButton kind="space" targetKey={scanTargetKey} disabled={!open} onValue={onLinkChange} />
          <IOSQrScanButton kind="space" targetKey={scanTargetKey} disabled={!open} onValue={onLinkChange} />
          {preview !== undefined && joinPreviewInput(state.link) !== null &&
            (network === "connecting" && (preview.phase === "loading" || preview.phase === "failed") ? (
              <NetworkLoader
                label={messages.shortCodes.connecting}
                caption={messages.shortCodes.connecting}
              />
            ) : (
              <ScopedJoinPreviewView
                preview={preview}
                access={previewAccess}
                full={full || scopedJoinPreviewIsFull(preview)}
                showFullNotice={!fullNoticeInFeedback}
                onRetry={onRetry ?? (() => undefined)}
                showHistory={showHistory}
                history={state.history}
                onHistoryChange={onHistoryChange}
              />
            ))}
          {/* #21: only the fields that apply: the name goes with a request the owner decides. */}
          {showNote && (
            <HubField
              label={text.joinDisplayNameLabel}
              description={text.joinDisplayNameHint}
              optionalLabel={text.optional}
              counter={`${utf8ByteLength(state.displayName)}/${DISPLAY_NAME_MAX_BYTES}`}
            >
              <HubTextField
                value={state.displayName}
                maxLength={DISPLAY_NAME_MAX_BYTES}
                onChange={(event) => onNameChange(clampUtf8Bytes(event.target.value, DISPLAY_NAME_MAX_BYTES))}
              />
            </HubField>
          )}
          {showNote && (
            <HubField
              label={text.joinNoteLabel}
              optionalLabel={text.optional}
              error={joinNoteFits(state.note) ? null : text.joinNoteTooLong}
              counter={`${joinNoteLength(state.note)} / ${JOIN_NOTE_MAX_CHARS}`}
            >
              <HubTextArea
                value={state.note}
                rowsMin={2}
                rowsMax={5}
                spellCheck
                onChange={(event) => onNoteChange?.(event.target.value)}
              />
            </HubField>
          )}
        </div>
    </HubFormDialog>
  );
}
