import { isMobileRuntime } from "../../platform/mobileRuntime";
import { CompactComposerMenu } from "./CompactComposerMenu";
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

import { Check, Paperclip, Pencil, Plus, Reply, SendHorizontal } from "lucide-react";
import { AlertIcon, CloseIcon } from "../icons/HubIcons";
import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type ClipboardEvent,
  type DragEvent,
  type FormEvent,
  type KeyboardEvent,
  type ReactNode,
  type Ref,
  type SyntheticEvent,
  type TextareaHTMLAttributes,
} from "react";

import { FEATURES } from "../../theme/featureSupport";
import { useOptionalI18n } from "../../../i18n/I18nProvider";
import { formatNumber } from "../../../i18n/format";
import { HubIconButton } from "../primitive/HubButton";
import { HubMenu, type HubMenuItem } from "../primitive/HubMenu";
import { HubTextArea } from "../primitive/HubTextArea";
import { announceMessage } from "../primitive/liveAnnouncer";
import { dragHasFiles, dragHasText, droppedComposerText } from "./composerDropModel";
import { estimateMayClip, fitPlaceholder, wrappedLineCount } from "./composerAutosize";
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
  /** The Files entry of the attach menu, when Create poll turns the button into one. */
  attachFiles?: string;
  /** The counter's text, formatted for the locale ("3,712 / 4,000"); default: the runtime locale's numbers. */
  counter?(value: number, max: number): string;
}

export interface HubComposerProps {
  value: string;
  onValueChange(value: string): void;
  /** Send or save; the owner reports the outcome through `sendState`. */
  onSubmit(): void;
  sendState: ComposerSendState;
  /** The reader may not write here: the input is read-only and `feedback` says why. */
  readOnly: boolean;
  feedback: ComposerFeedback | null;
  context?: ComposerContext | null;
  /** Picked file chips; null or absent when nothing is picked (a picked file counts as content). */
  attachments?: ReactNode;
  onAttach?(): void;
  /** Polls: present where the reader may create one; the plus becomes a menu. */
  onCreatePoll?(): void;
  /** Polls: the menu's create item, and the plus's name when the menu opens. */
  createPollLabel?: string;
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
  /** A status line in the footer (a newcomer's wait, a channel's slow mode). */
  hint?: ReactNode;
  inputRef?: Ref<HTMLTextAreaElement>;
  /** The attach button's glyph (default: a paperclip), where a concept draws another. */
  attachIcon?: ReactNode;
  /** The send glyph (default: a paper plane); an edit always saves with a check. */
  sendIcon?: ReactNode;
  /** Controls between the input and the send box (the emoji picker). */
  trailing?: ReactNode;
  /** Secondary actions with a wide toolbar and a compact menu presentation. */
  tools?: { buttons: ReactNode; items: readonly HubMenuItem[] };
  /**
   * The input's paste. The owner may take it (`preventDefault`) to route a file or a long text
   * elsewhere; a paste it leaves alone the input takes as ever.
   */
  onPaste?(event: ClipboardEvent<HTMLTextAreaElement>): void;
  /**
   * A text dropped on the composer (`text/plain`, or `text/uri-list` as its lines), from another
   * app or from this one: `start` and `end` are the selection to write over, the caret's when the
   * field is focused and the draft's end otherwise. A drop that carries files is the tray's, not
   * this one's. Absent (or read-only) the browser's own drop stays.
   */
  onDropText?(text: string, start: number, end: number): void;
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

const NARROW_WINDOW = "(max-width: 640px)";
// In a split view the five wide controls can take half of a 440 px bar.
const NARROW_BAR = 440;

function useCompactComposer() {
  const bar = useRef<HTMLDivElement>(null);
  const [compact, setCompact] = useState(() => isMobileRuntime() ||
    (typeof window !== "undefined" && window.matchMedia(NARROW_WINDOW).matches));
  useLayoutEffect(() => {
    const element = bar.current;
    if (isMobileRuntime() || element === null) return;
    const query = window.matchMedia(NARROW_WINDOW);
    // Observe the full bar, whose width does not depend on which buttons are showing.
    const update = () => setCompact(query.matches || element.offsetWidth <= NARROW_BAR);
    const observer = new ResizeObserver(update);
    observer.observe(element, { box: "border-box" });
    query.addEventListener("change", update);
    update();
    return () => {
      observer.disconnect();
      query.removeEventListener("change", update);
    };
  }, []);
  return { bar, compact };
}

export function HubComposer({
  value,
  onValueChange,
  onSubmit,
  sendState,
  readOnly,
  feedback,
  context,
  attachments,
  onAttach,
  onCreatePoll,
  createPollLabel,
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
  tools,
  onPaste,
  onDropText,
  onInputKeyDown,
  onInputSelect,
  inputAria,
}: HubComposerProps) {
  const { bar, compact } = useCompactComposer();
  const feedbackId = useId();
  const counterId = useId();
  const localeTag = useOptionalI18n()?.localeTag ?? "en";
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
  const latestValue = useRef(value);
  latestValue.current = value;
  /** The textarea's own metrics and a canvas for measuring a single line, per width/font scale. */
  const mobileMetrics = useRef<{
    key: string;
    line: number;
    padding: number;
    border: number;
    contentWidth: number;
    letterSpacing: number;
    font: string;
    canvas: CanvasRenderingContext2D | null;
  } | null>(null);
  const lastMobileHeight = useRef(0);
  /** The pending safety check: one rAF after the last estimate wrote a height. */
  const verifyFrame = useRef(0);
  /** The last corrected height, while the same text keeps growing; a later keystroke reuses it. */
  const verifiedHeight = useRef<{ text: string; height: number } | null>(null);
  /** The field's last measured inline size; reading it per keystroke would force layout. */
  const mobileWidth = useRef(-1);
  /** The visual viewport's height, read only on its events, never per keystroke. */
  const mobileViewport = useRef(0);
  /** The placeholder cut to the field's one line with an ellipsis ([`fitPlaceholder`]). */
  const [fittedPlaceholder, setFittedPlaceholder] = useState(placeholder);
  const [placeholderField, setPlaceholderField] = useState<HTMLTextAreaElement | null>(null);
  useLayoutEffect(() => {
    const element = placeholderField;
    if (element === null || typeof ResizeObserver === "undefined") {
      setFittedPlaceholder(placeholder);
      return undefined;
    }
    const canvas = document.createElement("canvas").getContext("2d");
    const fit = () => {
      const style = getComputedStyle(element, "::placeholder");
      const field = getComputedStyle(element);
      const width = element.clientWidth - (Number.parseFloat(field.paddingLeft) || 0)
        - (Number.parseFloat(field.paddingRight) || 0) - 1;
      if (canvas === null || width <= 0) {
        setFittedPlaceholder(placeholder);
        return;
      }
      canvas.font = style.font || field.font;
      const spacing = Number.parseFloat(style.letterSpacing) || 0;
      const measure = (run: string) => canvas.measureText(run).width + spacing * run.length;
      setFittedPlaceholder(fitPlaceholder(placeholder, measure, width));
    };
    fit();
    const observer = new ResizeObserver(fit);
    observer.observe(element);
    return () => observer.disconnect();
  }, [placeholder, placeholderField]);
  const attachInput = useCallback(
    (element: HTMLTextAreaElement | null) => {
      setPlaceholderField(element);
      input.current = element;
      mobileMetrics.current = null;
      lastMobileHeight.current = 0;
      mobileWidth.current = -1;
      if (typeof inputRef === "function") inputRef(element);
      else if (inputRef !== undefined && inputRef !== null) inputRef.current = element;
    },
    [inputRef],
  );
  /**
   * The estimate can be short (a ligature, an emoji cluster, a font the canvas measured
   * differently), and a keystroke whose estimate does not change can still make the real text
   * taller. Every non-empty input therefore schedules one rAF after the write to compare the
   * real `scrollHeight` with the field and grow it when needed, capped at the maximum. The
   * remembered corrected height keeps the next keystroke from writing the short estimate again.
   * At the cap the field is already border-box high: compare border-box against border-box so a
   * capped, scrolling field is not rewritten every frame.
   */
  const verifyHeight = useCallback(() => {
    const element = input.current, metrics = mobileMetrics.current;
    if (element === null || metrics === null) return;
    const scrollHeight = element.scrollHeight, clientHeight = element.clientHeight;
    if (scrollHeight <= clientHeight) return;
    const maximum = Number.parseFloat(element.style.maxBlockSize) || clientHeight;
    const real = Math.min(maximum, scrollHeight + metrics.border);
    const current = clientHeight + metrics.border;
    if (real <= current) return;
    element.style.blockSize = `${real}px`;
    element.style.overflowY = "auto";
    lastMobileHeight.current = real;
    verifiedHeight.current = { text: element.value, height: real };
  }, []);
  const scheduleVerify = useCallback(() => {
    if (verifyFrame.current !== 0) return;
    verifyFrame.current = requestAnimationFrame(() => {
      verifyFrame.current = 0;
      verifyHeight();
    });
  }, [verifyHeight]);
  useEffect(() => () => {
    if (verifyFrame.current !== 0) cancelAnimationFrame(verifyFrame.current);
  }, []);
  const resizeInput = useCallback((text: string) => {
    const element = input.current;
    if (element === null) return;
    if (isMobileRuntime()) {
      if (mobileWidth.current <= 0) mobileWidth.current = element.clientWidth;
      const width = mobileWidth.current;
      const fontScale = document.documentElement.style.getPropertyValue("--hub-mobile-font-scale");
      const key = `${width}:${fontScale}`;
      if (mobileMetrics.current?.key !== key) {
        const style = getComputedStyle(element);
        const paddingBlock = (Number.parseFloat(style.paddingTop) || 0) +
          (Number.parseFloat(style.paddingBottom) || 0);
        const paddingInline = (Number.parseFloat(style.paddingLeft) || 0) +
          (Number.parseFloat(style.paddingRight) || 0);
        const canvas = document.createElement("canvas").getContext("2d");
        mobileMetrics.current = {
          key,
          line: Number.parseFloat(style.lineHeight) || 24,
          padding: paddingBlock,
          border: (Number.parseFloat(style.borderTopWidth) || 0) +
            (Number.parseFloat(style.borderBottomWidth) || 0),
          contentWidth: Math.max(0, width - paddingInline),
          letterSpacing: Number.parseFloat(style.letterSpacing) || 0,
          font: style.font || `${style.fontStyle} ${style.fontWeight} ${style.fontSize} ${style.fontFamily}`,
          canvas,
        };
      }
      const metrics = mobileMetrics.current;
      if (mobileViewport.current <= 0) mobileViewport.current = mobileViewportHeight();
      const viewport = mobileViewport.current;
      const minimum = Math.max(48, metrics.line + metrics.padding + metrics.border);
      const maximum = Math.max(minimum,
        Math.min(5 * metrics.line + metrics.padding + metrics.border, viewport * .28));
      // A line that fits the field is the minimum height: measure its text, not the layout.
      // Multi-line text, or a line wider than the field, measures the content once.
      let measured: number;
      if (metrics.canvas !== null && metrics.contentWidth > 0) {
        metrics.canvas.font = metrics.font;
        const measure = (run: string) =>
          metrics.canvas!.measureText(run).width + metrics.letterSpacing * run.length;
        const lines = wrappedLineCount(text, measure, Math.max(1, metrics.contentWidth - 2));
        measured = lines * metrics.line + metrics.padding + metrics.border;
      } else {
        measured = element.scrollHeight + metrics.border;
      }
      const height = Math.max(minimum, Math.min(maximum, measured));
      // A verified height from the same text that grew by a keystroke is a lower bound: do not
      // write the short estimate again and make the field jump back for one frame.
      const verified = verifiedHeight.current;
      const remembered = verified !== null && text.startsWith(verified.text) ? verified.height : 0;
      const applied = Math.max(height, Math.min(maximum, remembered));
      if (text === "") verifiedHeight.current = null;
      // At the cap, or with text whose wrapping the canvas cannot be trusted to match, scroll
      // rather than clip; a hidden field must never cut off a line the estimate missed.
      const overflow = estimateMayClip(text, applied, maximum) ? "auto" : "hidden";
      // Only an actual height or scrollbar change lays the composer out again; a short message
      // keeps the minimum from the first keystroke.
      if (applied !== lastMobileHeight.current || element.style.minBlockSize === "" ||
        element.style.overflowY !== overflow) {
        element.style.minBlockSize = `${minimum}px`;
        element.style.maxBlockSize = `${maximum}px`;
        element.style.blockSize = `${applied}px`;
        element.style.overflowY = overflow;
        lastMobileHeight.current = applied;
      }
      // Even when the estimate and every written height stayed the same, the real text may have
      // grown by a line; the after-frame check runs on every non-empty input, not only a write.
      if (text !== "") scheduleVerify();
      return;
    }
    if (FEATURES.fieldSizing) return;
    element.style.blockSize = "auto";
    element.style.blockSize = `${element.scrollHeight}px`;
  }, [scheduleVerify]);
  useLayoutEffect(() => resizeInput(latestValue.current), [value, compact, resizeInput]);
  useLayoutEffect(() => {
    if (!isMobileRuntime()) return;
    // The phone's font scale changes the field's line height, so it counts as a viewport change.
    const readViewport = () => {
      const height = mobileViewportHeight();
      mobileViewport.current = height;
      return `${height}:${document.documentElement.style.getPropertyValue("--hub-mobile-font-scale")}`;
    };
    let frame = 0, width = -1, viewport = readViewport();
    const schedule = () => { if (!frame) frame = requestAnimationFrame(() => { frame = 0; resizeInput(latestValue.current); }); };
    const observer = new ResizeObserver(([entry]) => {
      if (entry && entry.contentRect.width !== width) {
        width = entry.contentRect.width;
        mobileWidth.current = -1;
        mobileMetrics.current = null;
        lastMobileHeight.current = 0;
        schedule();
      }
    });
    // A viewport event (the keyboard, a focus scroll) measures the field again only when what its
    // cap reads changed: every measure lays the page out.
    const viewportChanged = () => {
      const next = readViewport();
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

  const counterText = labels.counter ?? ((value: number, max: number) => defaultCounter(value, max, localeTag));

  const describedBy = [feedback === null ? null : feedbackId, counterVisible ? counterId : null]
    .filter((id): id is string => id !== null)
    .join(" ");

  // A text dropped on the composer belongs to the draft, not to the browser: it goes where the
  // caret is when the field has it, and after the draft otherwise. Files keep bubbling to the
  // conversation's own file-drop surface, which puts them in the tray.
  function handleDropTextOver(event: DragEvent<HTMLFormElement>) {
    if (readOnly || onDropText === undefined) return;
    const data = event.dataTransfer;
    if (data === null || dragHasFiles(data) || !dragHasText(data)) return;
    event.preventDefault();
    data.dropEffect = "copy";
  }

  function handleDropText(event: DragEvent<HTMLFormElement>) {
    if (readOnly || onDropText === undefined) return;
    const data = event.dataTransfer;
    if (data === null) return;
    // A drop with files keeps the files behaviour, even when it also carries their text.
    const text = droppedComposerText(data);
    if (text === null) return;
    event.preventDefault();
    event.stopPropagation();
    const field = input.current;
    const value = latestValue.current;
    const focused = field !== null && document.activeElement === field;
    onDropText(
      text,
      focused ? field.selectionStart ?? value.length : value.length,
      focused ? field.selectionEnd ?? value.length : value.length,
    );
  }

  return (
    <><form
      noValidate
      data-scope="composer"
      data-part="root"
      data-compact={compact ? "" : undefined}
      data-phase={phase}
      data-readonly={readOnly ? "" : undefined}
      data-editing={editing ? "" : undefined}
      data-replying={open && !editing ? "" : undefined}
      data-counter-near={counterVisible ? "" : undefined}
      data-drop-text={onDropText !== undefined && !readOnly ? "" : undefined}
      aria-busy={sending || undefined}
      onSubmit={handleSubmit}
      onKeyDown={handleFormKeyDown}
      onDragOver={handleDropTextOver}
      onDrop={handleDropText} className="hub-has-scope hub-scope-composer hub-has-part hub-part-root"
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
      <div ref={bar} data-scope="composer" data-part="bar" data-trailing={trailing === undefined || readOnly ? undefined : ""} className="hub-has-scope hub-scope-composer hub-has-part hub-part-bar">
        {onAttach !== undefined && (
          <span data-scope="composer" data-part="leading" className="hub-has-scope hub-scope-composer hub-has-part hub-part-leading">
            {compact ? <CompactComposerMenu onAttach={onAttach} disabled={readOnly || sending || attachBusy || attachBlockedReason !== null} busy={attachBusy}
              fileLabel={attachBlockedReason ?? labels.attachFiles ?? labels.attach ?? ""}
              items={tools?.items}
              onCreatePoll={onCreatePoll}
              createPollLabel={createPollLabel}
              onFiles={isMobileRuntime() ? onPickedFiles : undefined} /> : onCreatePoll === undefined ? <HubIconButton
              label={attachBlockedReason ?? labels.attach ?? ""}
              icon={attachIcon ?? <Paperclip focusable={false} />}
              aria-disabled={readOnly || sending || attachBusy || attachBlockedReason !== null || undefined}
              aria-busy={attachBusy || undefined}
              onClick={() => {
                if (!readOnly && !sending && !attachBusy && attachBlockedReason === null) onAttach();
              }}
            /> : <HubMenu
              label={createPollLabel ?? labels.attach ?? ""}
              items={[
                { id: "attach", label: attachBlockedReason ?? labels.attachFiles ?? labels.attach ?? "", icon: attachIcon ?? <Paperclip size={18} aria-hidden="true" />, disabled: readOnly || sending || attachBusy || attachBlockedReason !== null, onSelect: onAttach },
                ...(onCreatePoll === undefined ? [] : [{ id: "create-poll", label: createPollLabel ?? "", icon: <Plus size={18} aria-hidden="true" />, disabled: readOnly || sending, onSelect: onCreatePoll }]),
              ]}
              trigger={{ kind: "custom", render: (props) => <button {...props} type="button"
                className="hub-icon-button hub-icon-button-default"
                data-scope="icon-button" data-part="root" data-size="default"
                aria-label={attachBlockedReason ?? labels.attach ?? ""}
                aria-disabled={readOnly || sending || attachBusy || attachBlockedReason !== null || undefined}
                aria-busy={attachBusy || undefined}>
                {attachIcon ?? <Paperclip focusable={false} />}
              </button> }}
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
            placeholder={fittedPlaceholder}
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
            {!compact && tools?.buttons}
            {trailing}
          </span>
        )}
        <span data-scope="composer" data-part="send-slot" className="hub-has-scope hub-scope-composer hub-has-part hub-part-send-slot">
          <button
            type="submit"
            // Pressing Send keeps the field focused, so the next message can be typed at once (and a
            // phone keeps its keyboard up); Tab-then-Enter still reaches the button by keyboard.
            onPointerDown={(event) => event.preventDefault()}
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

function defaultCounter(value: number, max: number, localeTag: string): string {
  return `${formatNumber(value, localeTag, 0)} / ${formatNumber(max, localeTag, 0)}`;
}

/** The visible height a phone field's cap reads: the visual viewport, or less where the native window reports less. */
function mobileViewportHeight(): number {
  const visible = Number.parseFloat(document.documentElement.style.getPropertyValue("--hub-mobile-viewport-height"));
  return Math.min(window.visualViewport?.height ?? window.innerHeight, Number.isFinite(visible) && visible > 0 ? visible : Number.POSITIVE_INFINITY);
}
