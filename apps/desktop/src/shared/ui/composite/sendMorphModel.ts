// The composer's send control and keys (design-system 6.50, 8.2 B): which
// phase the fixed send box shows, when a key submits, and the counter in the
// reserved footer line. Pure; `HubComposer` applies it.

import { characterLength } from "../../format/textLimits";

/** What the owner reports about the current send. */
export type ComposerSendState = "idle" | "sending" | "confirmed" | "failed";

/** What the send box shows (design-system 8.2 B). */
export type SendPhase = "empty" | "ready" | "sending" | "confirmed" | "failed";

/** The check stays this long after a confirmed send (ring close, crossfade and the 500 ms hold). */
export const CONFIRMED_HOLD_MS = 780;
/** "Sending..." is announced only when a send takes longer than this. */
export const SENDING_ANNOUNCE_DELAY_MS = 1_000;

export interface SendPhaseInput {
  sendState: ComposerSendState;
  /** Text or a picked attachment is there to send. */
  hasContent: boolean;
  /** The confirmed check is still inside its hold (it gives way to a new draft). */
  confirmedHolding: boolean;
  /** The draft changed since the send failed: editing returns to ready. */
  editedSinceFailure: boolean;
  /** The draft is over the limit (the byte counter's hard limit). */
  overLimit: boolean;
}

export function sendPhase(input: SendPhaseInput): SendPhase {
  if (input.sendState === "sending") return "sending";
  if (input.confirmedHolding && !input.hasContent) return "confirmed";
  if (input.sendState === "failed" && !input.editedSinceFailure) return "failed";
  return input.hasContent && !input.overLimit ? "ready" : "empty";
}

/**
 * What the composer remembers across the owner's reports, derived during
 * render so the first frame of a new state is already right: the confirmed
 * hold (started by each transition into `confirmed`, ended only by its own
 * timer or a new send, never stuck by the owner leaving `confirmed` early)
 * and the draft at the moment a send failed.
 */
export interface SendTrack {
  previous: ComposerSendState;
  holding: boolean;
  /** Counts transitions into `confirmed`: each one restarts the hold timer. */
  holdSerial: number;
  failedValue: string | null;
}

export function initialSendTrack(sendState: ComposerSendState): SendTrack {
  return { previous: sendState, holding: false, holdSerial: 0, failedValue: null };
}

export function trackSendState(track: SendTrack, next: ComposerSendState, draft: string): SendTrack {
  if (next === track.previous) return track;
  const confirmed = next === "confirmed";
  return {
    previous: next,
    holding: confirmed ? true : next === "sending" ? false : track.holding,
    holdSerial: confirmed ? track.holdSerial + 1 : track.holdSerial,
    failedValue: next === "failed" ? draft : null,
  };
}

/** The hold timer fired (for `holdSerial`); a later hold is left running. */
export function expireHold(track: SendTrack, holdSerial: number): SendTrack {
  return track.holding && track.holdSerial === holdSerial ? { ...track, holding: false } : track;
}

/** Activation sends in `ready` and retries in `failed`; otherwise it is ignored (the box stays focusable). */
export function canActivate(phase: SendPhase, readOnly: boolean): boolean {
  if (readOnly) return false;
  return phase === "ready" || phase === "failed";
}

/** Which catalog label names the send control. */
export type SendLabelKey = "send" | "saveEdit" | "sending" | "sent" | "retry";

export function sendLabelKey(phase: SendPhase, editing: boolean): SendLabelKey {
  switch (phase) {
    case "sending":
      return "sending";
    case "confirmed":
      return "sent";
    case "failed":
      return "retry";
    case "empty":
    case "ready":
      return editing ? "saveEdit" : "send";
  }
}

/** The keyboard fields the composer's key rules read. */
export interface ComposerKey {
  key: string;
  shiftKey: boolean;
  ctrlKey: boolean;
  altKey: boolean;
  metaKey: boolean;
  /** `KeyboardEvent.isComposing`: an IME composition is active. */
  isComposing: boolean;
  /** 229 while an IME processes the key. */
  keyCode: number;
}

/** True while an IME composes or processes the key: WebKit sends 229 as it commits or cancels. */
export function isImeKey(event: Pick<ComposerKey, "isComposing" | "keyCode">): boolean {
  return event.isComposing || event.keyCode === 229;
}

function composing(event: ComposerKey): boolean {
  return isImeKey(event);
}

/** Enter sends; Shift+Enter inserts a newline; never while an IME composes (design-system 6.13). */
export function isSubmitKey(event: ComposerKey): boolean {
  if (event.key !== "Enter" || composing(event)) return false;
  return !event.shiftKey && !event.ctrlKey && !event.altKey && !event.metaKey;
}

/** Up in an empty composer edits the last own message (Spaces). */
export function isEditLastKey(event: ComposerKey, empty: boolean): boolean {
  if (!empty || event.key !== "ArrowUp" || composing(event)) return false;
  return !event.shiftKey && !event.ctrlKey && !event.altKey && !event.metaKey;
}

/**
 * The input's own `maxLength`, only without a counter: a counter's limit is in characters (code
 * points, which the input's UTF-16 `maxLength` cannot count) or bytes, checked by `counterView`.
 */
export function inputMaxLength(maxLength: number | undefined, counter: ComposerCounter | undefined): number | undefined {
  return counter === undefined ? maxLength : undefined;
}

/** Escape cancels an edit; an IME uses it to cancel its own composition first. */
export function isCancelKey(event: ComposerKey): boolean {
  return event.key === "Escape" && !composing(event);
}

/**
 * The counter rule: a character counter that appears from a threshold (every
 * message composer: 3,600 of 4,000), with the UTF-8 byte bound the native send
 * also checks where the text has one (`maxBytes`: a text over it is over the
 * limit, though the counter counts characters), or a byte counter that always
 * shows.
 */
export type ComposerCounter = { showFrom: number; maxBytes?: number } | { bytes: true };

export interface CounterView {
  visible: boolean;
  value: number;
  max: number;
  over: boolean;
}

const encoder = new TextEncoder();

export function utf8Length(text: string): number {
  return encoder.encode(text).length;
}

/** A limit without a counter rule still limits characters; the counter just never shows. */
export function counterView(
  text: string,
  maxLength: number | undefined,
  counter: ComposerCounter | undefined,
): CounterView {
  if (maxLength === undefined) return { visible: false, value: text.length, max: 0, over: false };
  if (counter === undefined) {
    return { visible: false, value: text.length, max: maxLength, over: text.length > maxLength };
  }
  if ("bytes" in counter) {
    const bytes = utf8Length(text);
    return { visible: true, value: bytes, max: maxLength, over: bytes > maxLength };
  }
  const characters = characterLength(text);
  return {
    visible: characters >= counter.showFrom,
    value: characters,
    max: maxLength,
    over: characters > maxLength || (counter.maxBytes !== undefined && utf8Length(text) > counter.maxBytes),
  };
}
