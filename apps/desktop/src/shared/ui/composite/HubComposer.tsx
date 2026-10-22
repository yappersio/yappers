import { isMobileRuntime } from "../../platform/mobileRuntime";
import { MobileAttachmentButton } from "../../../mobile/MobileAttachmentButton";
import { mobileHaptic } from "../../../mobile/mobileHaptic";
import "../../../mobile/MobileComposer.css";
// Composer (design-system 6.50, 8.2 B and C): a form with a multi-line input
// that grows from one to eight rows, a fixed square send box that morphs
// through its phases, a context strip for editing a message, a feedback
// strip for read-only notes and send errors, an attachments slot and a
// reserved footer line for the counter and hints. Nothing inside moves the
// caret: the strips open above the input, so the composer grows upward
// while the pinned timeline keeps the newest message in view. The same strip
// says "Replying to ..." (test round 1, T20): a reply is not an edit, so the
// input stays as it is and the send box keeps sending.
//
// The owner may take over the input's paste (a file or a long text goes to its
// tray or a prompt), its keys (a suggestion list picks with Enter, Tab and the
// arrows) and its caret (the list follows it), and adds controls after the
// input (the emoji picker).
//
// While sending, the form is `aria-busy` and the input stays writable (MC3
// finding F2: nothing typed meanwhile is lost; the owner decides what a new
// Enter does); focus stays in the input. Enter sends and Shift+Enter inserts a newline, never
// while an IME composes (`isComposing`, keyCode 229); Up in an empty
// composer edits the last own message where the owner supports it; Escape
// cancels an edit.

import { Check, Paperclip, Pencil, Reply, SendHorizontal } from "lucide-react";
import { AlertIcon, CloseIcon } from "../icons/HubIcons";
import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type ClipboardEvent,
  type FormEvent,
  type KeyboardEvent,
  type ReactNode,
  type Ref,
  type SyntheticEvent,
  type TextareaHTMLAttributes,
} from "react";

import { FEATURES } from "../../theme/featureSupport";
import { HubIconButton } from "../primitive/HubButton";
import { HubTextArea } from "../primitive/HubTextArea";
import { announceMessage } from "../primitive/liveAnnouncer";
import {
  CONFIRMED_HOLD_MS,
  SENDING_ANNOUNCE_DELAY_MS,
  canActivate,
  counterView,
  expireHold,
  initialSendTrack,
  inputMaxLength,
  isCancelKey,
  isEditLastKey,
  isSubmitKey,
  sendLabelKey,
  sendPhase,
  trackSendState,
  type ComposerKey,
  type ComposerCounter,
  type ComposerSendState,
} from "./sendMorphModel";

export type { ComposerCounter, ComposerSendState };

export interface ComposerFeedback {
  tone: "neutral" | "danger";
  text: string;
}

/** The edit strip (design-system 8.2 C), also the reply strip (test round 1, T20). */
export interface ComposerContext {
  /**
   * What the strip is: an edit of a message (the default) or a reply to one. Only an edit changes
   * the input and the send box.
   */
  kind?: "edit" | "reply";
  /** "Editing message", "Replying to Aiko". */
  title: string;
  /** An excerpt of the message being edited or answered. */
  excerpt: string;
  /** Key hints ("Esc to cancel, Enter to save"), composed by the owner from `HubKbd`s. */
  hint?: ReactNode;
  cancelLabel: string;
  onCancel(): void;
  /** Set when the message was deleted remotely: the strip says so and Save is disabled. */
  unavailable?: string | null;
}

export interface HubComposerLabels {
  send: string;
  saveEdit: string;
  /** Also announced when a send takes longer than a second. */
  sending: string;
  sent: string;
  retry: string;
  /** The attach button's name (needed with `onAttach`). */
  attach?: string;
  /** The counter's text, formatted for the locale ("3,712 / 4,000"); default: the runtime locale's numbers. */
  counter?(value: number, max: number): string;
}

export interface HubComposerProps {
  value: string;
  onValueChange(value: string): void;
  /** Send or save; the owner reports the outcome through `sendState`. */
  onSubmit(): void;
  sendState: ComposerSendState;
  /** Determinate progress (0 to 1) while an attachment send reports bytes. */
  sendProgress?: number | null;
  /** The reader may not write here: the input is read-only and `feedback` says why. */
  readOnly: boolean;
  feedback: ComposerFeedback | null;
  context?: ComposerContext | null;
  /** Picked file chips; null or absent when nothing is picked (a picked file counts as content). */
  attachments?: ReactNode;
  onAttach?(): void;
  onPickedFiles?(files: File[]): Promise<void>;
  attachBusy?: boolean;
  /** The attach button is off for this reason (a newcomer's first day, #56); its name says so. */
  attachBlockedReason?: string | null;
  /** The draft may not go as it is (a newcomer's link, #56): Send stays off; the hint says why. */
  sendBlocked?: boolean;
  /**
   * The limit: characters for a `showFrom` counter (also the input's
   * `maxLength`), UTF-8 bytes for a `bytes` counter (sending is refused
   * above it).
   */
  maxLength?: number;
  counter?: ComposerCounter;
  placeholder: string;
  /** The input's accessible name. */
  label: string;
  /** Up in an empty composer (Spaces: edit the last own message). */
  onEditLast?(): void;
  labels: HubComposerLabels;
  /** A hint in the footer line (Relay's "Enter to send"). */
  hint?: ReactNode;
  inputRef?: Ref<HTMLTextAreaElement>;
  /** The attach button's glyph (default: a paperclip), where a concept draws another. */
  attachIcon?: ReactNode;
  /** The send glyph (default: a paper plane); an edit always saves with a check. */
  sendIcon?: ReactNode;
  /** Controls between the input and the send box (the emoji picker). */
  trailing?: ReactNode;
  /**
   * The input's paste. The owner may take it (`preventDefault`) to route a file or a long text
   * elsewhere; a paste it leaves alone the input takes as ever.
   */
  onPaste?(event: ClipboardEvent<HTMLTextAreaElement>): void;
  /**
   * Called first for every key in the input. An owner that takes the key (a suggestion list picking
   * with Enter, Tab or the arrows) calls `preventDefault`, and the composer leaves the key alone.
   */
  onInputKeyDown?(event: KeyboardEvent<HTMLTextAreaElement>): void;
  /** The caret or the selection moved (a suggestion list follows the caret). */
  onInputSelect?(event: SyntheticEvent<HTMLTextAreaElement>): void;
  /** The wiring of a list the owner shows for the input (a listbox of suggestions). */
  inputAria?: Pick<
    TextareaHTMLAttributes<HTMLTextAreaElement>,
    "aria-activedescendant" | "aria-autocomplete" | "aria-controls" | "aria-haspopup"
  >;
}

export function HubComposer({
  value,
  onValueChange,
  onSubmit,
  sendState,
  sendProgress,
  readOnly,
  feedback,
  context,
  attachments,
  onAttach,
  onPickedFiles,
  attachBusy = false,
  attachBlockedReason = null,
  sendBlocked = false,
  maxLength,
  counter,
  placeholder,
  label,
  onEditLast,
  labels,
  hint,
  inputRef,
  attachIcon,
  sendIcon,
  trailing,
  onPaste,
  onInputKeyDown,
  onInputSelect,
  inputAria,
}: HubComposerProps) {
  const feedbackId = useId();
  const counterId = useId();
  const lastContext = useRef<ComposerContext | null>(null);
  if (context !== undefined && context !== null) lastContext.current = context;
  const shownContext = context ?? lastContext.current;
  const open = context !== undefined && context !== null;
  const editing = open && (context.kind ?? "edit") === "edit";
  const unavailable = context?.unavailable ?? null;

  // The owner's reports, tracked during render (derived state), so the commit that
  // brings `confirmed` or `failed` already shows it.
  const [track, setTrack] = useState(() => initialSendTrack(sendState));
  let current = track;
  if (track.previous !== sendState) {
    current = trackSendState(track, sendState, value);
    setTrack(current);
  }
  const { holding, holdSerial } = current;
  useEffect(() => {
    if (!holding) return undefined;
    const timer = window.setTimeout(() => setTrack((latest) => expireHold(latest, holdSerial)), CONFIRMED_HOLD_MS);
    return () => window.clearTimeout(timer);
  }, [holding, holdSerial]);

  // "Sending..." is announced only when a send takes longer than a second.
  const sendingLabel = useRef(labels.sending);
  sendingLabel.current = labels.sending;
  useEffect(() => {
    if (sendState !== "sending") return undefined;
    const timer = window.setTimeout(() => announceMessage(sendingLabel.current), SENDING_ANNOUNCE_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, [sendState]);

  // Auto-grow: `field-sizing: content` in CSS; where it is missing, a measured height (5.6).
  const input = useRef<HTMLTextAreaElement | null>(null);
  const attachInput = useCallback(
    (element: HTMLTextAreaElement | null) => {
      input.current = element;
      if (typeof inputRef === "function") inputRef(element);
      else if (inputRef !== undefined && inputRef !== null) inputRef.current = element;
    },
    [inputRef],
  );
  const resizeInput = useCallback(() => {
    const element = input.current;
    if (element === null) return;
    if (isMobileRuntime()) {
      const style = getComputedStyle(element);
      const line = Number.parseFloat(style.lineHeight) || 24;
      const padding = (Number.parseFloat(style.paddingTop) || 0) + (Number.parseFloat(style.paddingBottom) || 0);
      const border = (Number.parseFloat(style.borderTopWidth) || 0) + (Number.parseFloat(style.borderBottomWidth) || 0);
      const viewport = mobileViewportHeight();
      const minimum = Math.max(48, line + padding + border);
      const maximum = Math.max(minimum, Math.min(5 * line + padding + border, viewport * .28));
      // Measure from zero, including padding once. Never let the textarea's previous
      // intrinsic/min height feed its next measurement when the Android IME resizes.
      element.style.minBlockSize = "0px";
      element.style.maxBlockSize = "none";
      element.style.blockSize = "0px";
      const measured = element.scrollHeight + border;
      element.style.minBlockSize = `${minimum}px`;
      element.style.maxBlockSize = `${maximum}px`;
      element.style.blockSize = `${Math.max(minimum, Math.min(maximum, measured))}px`;
      element.style.overflowY = measured > maximum ? "auto" : "hidden";
      return;
    }
    if (FEATURES.fieldSizing) return;
    element.style.blockSize = "auto";
    element.style.blockSize = `${element.scrollHeight}px`;
  }, []);
  useLayoutEffect(() => resizeInput(), [value, resizeInput]);
  useLayoutEffect(() => {
    if (!isMobileRuntime()) return;
    // The phone's font scale changes the field's line height, so it counts as a viewport change.
    const viewportKey = () => `${mobileViewportHeight()}:${document.documentElement.style.getPropertyValue("--hub-mobile-font-scale")}`;
    let frame = 0, width = -1, viewport = viewportKey();
    const schedule = () => { if (!frame) frame = requestAnimationFrame(() => { frame = 0; resizeInput(); }); };
    const observer = new ResizeObserver(([entry]) => {
      if (entry && entry.contentRect.width !== width) { width = entry.contentRect.width; schedule(); }
    });
    // A viewport event (the keyboard, a focus scroll) measures the field again only when what its
    // cap reads changed: every measure lays the page out.
    const viewportChanged = () => {
      const next = viewportKey();
      if (next !== viewport) { viewport = next; schedule(); }
    };
    const element = input.current;
    if (element?.parentElement) observer.observe(element.parentElement);
    window.visualViewport?.addEventListener("resize", viewportChanged);
    window.addEventListener("hub:mobile-viewport", viewportChanged);
    return () => { observer.disconnect(); if (frame) cancelAnimationFrame(frame);
      window.visualViewport?.removeEventListener("resize", viewportChanged); window.removeEventListener("hub:mobile-viewport", viewportChanged); };
  }, [resizeInput]);

  // Opening an edit loads the message text with the caret at its end (8.2 C).
  useLayoutEffect(() => {
    const element = input.current;
    if (!editing || element === null) return;
    element.focus({ preventScroll: true });
    element.setSelectionRange(element.value.length, element.value.length);
  }, [editing]);

  const count = counterView(value, maxLength, counter);
  const counterVisible = isMobileRuntime()
    ? counter !== undefined && count.max > 0 && count.value >= Math.floor(count.max * .8)
    : count.visible;
  const hasAttachments = attachments !== undefined && attachments !== null;
  const phase = sendPhase({
    sendState,
    hasContent: value.trim().length > 0 || hasAttachments,
    confirmedHolding: holding,
    editedSinceFailure: current.failedValue !== null && current.failedValue !== value,
    overLimit: count.over,
  });
  const blocked = readOnly || unavailable !== null || sendBlocked;
  const activatable = canActivate(phase, blocked);
  const sending = phase === "sending";
  const sendLabel = labels[sendLabelKey(phase, editing)];
  const determinate = sending && sendProgress !== undefined && sendProgress !== null;

  function submit() {
    if (activatable) {
      const field = input.current;
      const keepFocus = isMobileRuntime() && field !== null && document.activeElement === field;
      mobileHaptic("send"); onSubmit();
      if (keepFocus && field.isConnected && input.current === field) field.focus({ preventScroll: true });
    }
  }

  function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    submit();
  }

  function handleInputKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    onInputKeyDown?.(event);
    if (event.defaultPrevented) return;
    const key = composerKey(event);
    if (isSubmitKey(key)) {
      event.preventDefault();
      submit();
      return;
    }
    const empty = value.length === 0 && !hasAttachments;
    if (onEditLast !== undefined && !editing && !readOnly && isEditLastKey(key, empty)) {
      event.preventDefault();
      onEditLast();
    }
  }

  // Escape cancels an edit or a reply wherever focus is inside the composer (8.2 C), unless a layer
  // or the owner took the key first (a suggestion list closes before the reply does), and never
  // for a key that comes from a layer portaled out of the form (the emoji picker).
  function handleFormKeyDown(event: KeyboardEvent<HTMLFormElement>) {
    if (context === undefined || context === null || event.defaultPrevented) return;
    if (!event.currentTarget.contains(event.target as Node) || !isCancelKey(composerKey(event))) return;
    event.preventDefault();
    context.onCancel();
  }

  const counterText = labels.counter ?? defaultCounter;

  const describedBy = [feedback === null ? null : feedbackId, counterVisible ? counterId : null]
    .filter((id): id is string => id !== null)
    .join(" ");

  return (
    <><form
      noValidate
      data-scope="composer"
      data-part="root"
      data-phase={phase}
      data-readonly={readOnly ? "" : undefined}
      data-editing={editing ? "" : undefined}
      data-replying={open && !editing ? "" : undefined}
      data-counter-near={counterVisible ? "" : undefined}
      aria-busy={sending || undefined}
      onSubmit={handleSubmit}
      onKeyDown={handleFormKeyDown} className="hub-has-scope hub-scope-composer hub-has-part hub-part-root"
    >
      <div
        data-scope="composer"
        data-part="context"
        data-state={open ? "open" : "closed"}
        data-kind={shownContext?.kind ?? "edit"}
        data-unavailable={unavailable !== null ? "" : undefined}
        aria-hidden={open ? undefined : true} className="hub-has-scope hub-scope-composer hub-has-part hub-part-context"
      >
        {shownContext !== null && (
          <div data-scope="composer" data-part="context-body" className="hub-has-scope hub-scope-composer hub-has-part hub-part-context-body">
            {shownContext.kind === "reply" ? (
              <Reply aria-hidden="true" focusable={false} data-scope="composer" data-part="context-icon" className="hub-has-scope hub-scope-composer hub-has-part hub-part-context-icon" />
            ) : (
              <Pencil aria-hidden="true" focusable={false} data-scope="composer" data-part="context-icon" className="hub-has-scope hub-scope-composer hub-has-part hub-part-context-icon" />
            )}
            <span data-scope="composer" data-part="context-title" data-type="caption" className="hub-has-scope hub-scope-composer hub-has-part hub-part-context-title">
              {shownContext.title}
            </span>
            <span data-scope="composer" data-part="context-excerpt" data-type="caption" dir="auto" data-truncate="" className="hub-has-scope hub-scope-composer hub-has-part hub-part-context-excerpt">
              {shownContext.unavailable ?? shownContext.excerpt}
            </span>
            {shownContext.hint !== undefined && (
              <span data-scope="composer" data-part="context-hint" data-type="meta" className="hub-has-scope hub-scope-composer hub-has-part hub-part-context-hint">
                {shownContext.hint}
              </span>
            )}
            <span data-scope="composer" data-part="context-cancel" className="hub-has-scope hub-scope-composer hub-has-part hub-part-context-cancel">
              <HubIconButton
                label={shownContext.cancelLabel}
                size="sm"
                icon={<CloseIcon focusable={false} />}
                tabIndex={open ? undefined : -1}
                onClick={() => context?.onCancel()}
              />
            </span>
          </div>
        )}
      </div>
      <div
        id={feedbackId}
        data-scope="composer"
        data-part="feedback"
        data-state={feedback === null || readOnly ? "closed" : "open"}
        data-tone={feedback?.tone}
        role="status" className="hub-has-scope hub-scope-composer hub-has-part hub-part-feedback"
      >
        {feedback !== null && !readOnly && (
          <span data-scope="composer" data-part="feedback-text" data-type="caption" className="hub-has-scope hub-scope-composer hub-has-part hub-part-feedback-text">
            {feedback.text}
          </span>
        )}
      </div>
      {hasAttachments && (
        <div data-scope="composer" data-part="attachments" className="hub-has-scope hub-scope-composer hub-has-part hub-part-attachments">
          {attachments}
        </div>
      )}
      <div data-scope="composer" data-part="bar" data-trailing={trailing === undefined || readOnly ? undefined : ""} className="hub-has-scope hub-scope-composer hub-has-part hub-part-bar">
        {onAttach !== undefined && (
          <span data-scope="composer" data-part="leading" className="hub-has-scope hub-scope-composer hub-has-part hub-part-leading">
            {isMobileRuntime() ? <MobileAttachmentButton onAttach={onAttach} disabled={readOnly || sending || attachBusy || attachBlockedReason !== null} busy={attachBusy}
              label={attachBlockedReason ?? labels.attach ?? ""} icon={attachIcon}
              onFiles={onPickedFiles} /> : <HubIconButton
              label={attachBlockedReason ?? labels.attach ?? ""}
              icon={attachIcon ?? <Paperclip focusable={false} />}
              aria-disabled={readOnly || sending || attachBusy || attachBlockedReason !== null || undefined}
              aria-busy={attachBusy || undefined}
              onClick={() => {
                if (!readOnly && !sending && !attachBusy && attachBlockedReason === null) onAttach();
              }}
            />}
          </span>
        )}
        <div data-scope="composer" data-part="control" className="hub-has-scope hub-scope-composer hub-has-part hub-part-control">
          {/* Locked (a new-member wait): a notice in the field's place, never a focusable read-only input that phones
              still focus and offer a paste callout for. */}
          {readOnly ? (
            <p data-scope="composer" data-part="locked" data-type="caption" role="status"
              className="hub-has-scope hub-scope-composer hub-has-part hub-part-locked"
            >
              {feedback?.text ?? placeholder}
            </p>
          ) : <HubTextArea
            ref={attachInput}
            rowsMin={1}
            rowsMax={8}
            rows={1}
            value={value}
            placeholder={placeholder}
            aria-label={label}
            aria-describedby={describedBy.length > 0 ? describedBy : undefined}
            aria-readonly={readOnly || undefined}
            readOnly={readOnly}
            maxLength={inputMaxLength(maxLength, counter)}
            autoCapitalize="off"
            dir="auto"
            {...inputAria}
            onChange={(event) => onValueChange(event.target.value)}
            onKeyDown={handleInputKeyDown}
            onPaste={onPaste}
            onSelect={onInputSelect}
          />}
        </div>
        {trailing !== undefined && !readOnly && (
          <span data-scope="composer" data-part="trailing" className="hub-has-scope hub-scope-composer hub-has-part hub-part-trailing">
            {trailing}
          </span>
        )}
        <span data-scope="composer" data-part="send-slot" className="hub-has-scope hub-scope-composer hub-has-part hub-part-send-slot">
          <button
            type="submit"
            onPointerDown={(event) => { if (isMobileRuntime()) event.preventDefault(); }}
            data-scope="composer"
            data-part="send"
            // A draft that may not go (#56) looks like an empty one: Send is off, the hint says why.
            data-phase={sendBlocked && phase === "ready" ? "empty" : phase}
            data-mode={editing ? "edit" : "send"}
            aria-label={sendLabel}
            aria-disabled={activatable ? undefined : true} className="hub-has-scope hub-scope-composer hub-has-part hub-part-send"
          >
            <span data-scope="composer" data-part="send-glyph" aria-hidden="true" className="hub-has-scope hub-scope-composer hub-has-part hub-part-send-glyph">
              {editing ? <Check focusable={false} /> : (sendIcon ?? <SendHorizontal focusable={false} />)}
            </span>
            <svg
              data-scope="composer"
              data-part="send-ring"
              data-determinate={determinate ? "" : undefined}
              viewBox="0 0 36 36"
              aria-hidden="true"
              focusable={false} className="hub-has-scope hub-scope-composer hub-has-part hub-part-send-ring"
            >
              <circle
                cx="18"
                cy="18"
                r="15"
                pathLength={100}
                strokeDasharray="100"
                strokeDashoffset={determinate ? 100 - Math.min(1, Math.max(0, sendProgress)) * 100 : undefined}
              />
            </svg>
            <span data-scope="composer" data-part="send-dots" aria-hidden="true" className="hub-has-scope hub-scope-composer hub-has-part hub-part-send-dots">
              <span />
              <span />
              <span />
            </span>
            <span data-scope="composer" data-part="send-done" aria-hidden="true" className="hub-has-scope hub-scope-composer hub-has-part hub-part-send-done">
              <Check focusable={false} />
            </span>
            <span data-scope="composer" data-part="send-failed" aria-hidden="true" className="hub-has-scope hub-scope-composer hub-has-part hub-part-send-failed">
              <AlertIcon focusable={false} />
            </span>
          </button>
        </span>
      </div>
      <div data-scope="composer" data-part="footer" data-type="meta" className="hub-has-scope hub-scope-composer hub-has-part hub-part-footer">
        <span data-scope="composer" data-part="hint" className="hub-has-scope hub-scope-composer hub-has-part hub-part-hint">
          {hint}
        </span>
        <span
          id={counterId}
          data-scope="composer"
          data-part="counter"
          data-numeric=""
          data-visible={counterVisible ? "" : undefined}
          data-invalid={count.over ? "" : undefined}
          aria-hidden={counterVisible ? undefined : true} className="hub-has-scope hub-scope-composer hub-has-part hub-part-counter"
        >
          {counterVisible ? counterText(count.value, count.max) : null}
        </span>
      </div>
    </form></>
  );
}

function composerKey(event: KeyboardEvent<HTMLElement>): ComposerKey {
  return {
    key: event.key,
    shiftKey: event.shiftKey,
    ctrlKey: event.ctrlKey,
    altKey: event.altKey,
    metaKey: event.metaKey,
    isComposing: event.nativeEvent.isComposing,
    keyCode: event.keyCode,
  };
}

const numbers = new Intl.NumberFormat();

function defaultCounter(value: number, max: number): string {
  return `${numbers.format(value)} / ${numbers.format(max)}`;
}

/** The visible height a phone field's cap reads: the visual viewport, or less where the native window reports less. */
function mobileViewportHeight(): number {
  const visible = Number.parseFloat(document.documentElement.style.getPropertyValue("--hub-mobile-viewport-height"));
  return Math.min(window.visualViewport?.height ?? window.innerHeight, Number.isFinite(visible) && visible > 0 ? visible : Number.POSITIVE_INFINITY);
}
