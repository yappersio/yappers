// The DM voice call as the UI shows it (`docs/design/dm-calls.md`): the backend's phase and
// direction folded into one stage the views switch on, what the header button and the panel say
// about it, and what a finished call (a log entry) becomes: a line in the conversation and, for
// some outcomes, a quiet notice. Pure: no React, store or bridge calls, so every phase and every
// outcome is a table the tests walk.

import type {
  DmCall,
  DmCallDirection,
  DmCallLogEntry,
  DmCallMediaError,
  DmCallOutcome,
  DmCallSpeakers,
  DmCallState,
} from "../../../bridge/dmCallsBridge";
import type { MessageCatalog } from "../../../i18n/types";

export const IDLE_DM_CALL_STATE: DmCallState = {
  owner: null,
  call: null,
  cameraOnAccept: false,
  permissionPending: false,
  permissionDenied: false,
  mediaActive: false,
  mediaError: null,
  deviceState: null,
  muted: false,
  deafened: false,
};

/**
 * Where a call stands, as the person meets it. Outgoing: `calling` until one of the friend's
 * devices rings, then `ringing`. Incoming: `incoming` while this device rings. `connecting` is an
 * accepted call waiting for the caller's media; `in_call` is media running.
 */
export type DmCallStage = "calling" | "ringing" | "incoming" | "connecting" | "in_call";

export function dmCallStage(call: DmCall): DmCallStage {
  if (call.phase === "in_call") return "in_call";
  if (call.phase === "connecting") return "connecting";
  if (call.direction === "incoming") return "incoming";
  return call.peerRinging ? "ringing" : "calling";
}

/** A call this device rings out on: nobody has answered yet. */
export function isRingingOut(stage: DmCallStage): boolean {
  return stage === "calling" || stage === "ringing";
}

/** A call that holds this device's one-call slot: everything but a ring nobody answered here. */
export function dmCallHoldsSlot(call: DmCall): boolean {
  return dmCallStage(call) !== "incoming";
}

/** The current call, when it is with `peerAccountId`. */
export function dmCallWith(state: DmCallState, peerAccountId: string): DmCall | null {
  return state.call !== null && state.call.peerAccountId === peerAccountId ? state.call : null;
}

/** The ring that shows here (the incoming call card), else `null`. */
export function dmCallRing(state: DmCallState): DmCall | null {
  return state.call !== null && dmCallStage(state.call) === "incoming" ? state.call : null;
}

/**
 * Whether a call answered on a native surface (the lock screen, CallKit) still needs this
 * webview's OS permission step (#187). Once the step answers, the host clears the flag.
 */
export function dmCallNeedsPermission(state: Pick<DmCallState, "call" | "permissionPending">): boolean {
  return state.permissionPending && state.call !== null &&
    dmCallHeldStage(state.call) !== null;
}

/** Whether the state has media to mute or deafen: every call but an unanswered ring has. */
export function dmCallHasControls(state: DmCallState): boolean {
  return state.call !== null && dmCallHoldsSlot(state.call);
}

// -- The header button -------------------------------------------------------------------------

export type DmCallButtonState =
  | "ready"
  | "pending"
  | "offline"
  | "calling"
  | "incoming"
  | "in_call";

/**
 * What the call button of the conversation with `peerAccountId` offers. A call with this friend
 * decides first (it is theirs to end or answer, not to start again); then a command running
 * anywhere, then the network. Only `ready` starts a call: a call with someone else or in a voice
 * channel is still `ready`, and starting it asks first (`callArbiter.ts`).
 */
export function dmCallButtonState(input: {
  call: DmCall | null;
  pending: boolean;
  networkReady: boolean;
  peerAccountId: string;
}): DmCallButtonState {
  const { call } = input;
  if (call !== null && call.peerAccountId === input.peerAccountId) {
    switch (dmCallStage(call)) {
      case "calling":
      case "ringing":
        return "calling";
      case "incoming":
        return "incoming";
      case "connecting":
      case "in_call":
        return "in_call";
    }
  }
  if (input.pending) return "pending";
  return input.networkReady ? "ready" : "offline";
}

// -- The panel and the view --------------------------------------------------------------------

/** A stage of a call that holds the slot: the panel and the view show these, never a ring. */
export type DmHeldStage = Exclude<DmCallStage, "incoming">;

/** The state line of the panel and of the view: what the call is doing, and whether audio runs. */
export type DmCallDisplay = "calling" | "ringing" | "connecting" | "connected" | "no_audio";

export function dmCallDisplay(
  stage: DmHeldStage,
  mediaError: DmCallMediaError | null,
): DmCallDisplay {
  if (stage !== "in_call") return stage;
  return mediaError === null ? "connected" : "no_audio";
}

/** What the panel and the chip say of a call with `name`, by what it is doing. */
export function dmCallStateText(
  text: MessageCatalog["calls"],
  display: DmCallDisplay,
  name: string,
): string {
  switch (display) {
    case "calling":
      return text.panelCalling(name);
    case "ringing":
      return text.panelRinging(name);
    case "connecting":
      return text.panelConnecting(name);
    case "connected":
    case "no_audio":
      return text.panelInCall(name);
  }
}

/** The held stage of `call`, or `null` for a ring nobody answered here. */
export function dmCallHeldStage(call: DmCall): DmHeldStage | null {
  const stage = dmCallStage(call);
  return stage === "incoming" ? null : stage;
}

// -- What a finished call becomes --------------------------------------------------------------

export type DmCallLineIcon = "incoming" | "outgoing" | "missed" | "off" | "forwarded";

export interface DmCallLineModel {
  icon: DmCallLineIcon;
  /** The call went unanswered or broke: the line takes the attention tint. */
  attention: boolean;
}

/** The icon and tint of a call line, by how the call ended and which way it went. */
export function dmCallLineModel(
  outcome: DmCallOutcome,
  direction: DmCallDirection,
): DmCallLineModel {
  const incoming = direction === "incoming";
  switch (outcome) {
    case "completed":
      return { icon: incoming ? "incoming" : "outgoing", attention: false };
    case "missed":
      return { icon: "missed", attention: true };
    case "busy":
      return { icon: incoming ? "missed" : "off", attention: incoming };
    case "answered_elsewhere":
      return { icon: "forwarded", attention: false };
    case "failed":
      return { icon: "off", attention: true };
    case "no_answer":
    case "declined":
    case "declined_try_later":
    case "unavailable":
    case "cancelled":
      return { icon: "off", attention: false };
  }
}

/** The length of a completed call in whole seconds, from the log entry. */
export function dmCallLengthSeconds(durationMs: number): number {
  return Math.max(0, Math.floor(durationMs / 1000));
}

export type DmCallNoticeKind =
  | "busy_incoming"
  | "missed"
  | "no_answer"
  | "declined"
  | "declined_try_later"
  | "busy"
  | "unavailable"
  | "failed"
  | "answered_elsewhere";

/**
 * The quiet notice a finished call earns, when the person would otherwise not learn how it went
 * (the conversation's line is out of sight): every way an outgoing call fails to connect, a
 * ring that went unanswered here, a caller who found this device busy, a ring another device
 * answered or declined, and a call that broke. A call that ended by a hang-up, a decline made here or a
 * cancel earns none.
 */
export function dmCallEndNotice(entry: DmCallLogEntry): DmCallNoticeKind | null {
  if (entry.direction === "incoming") {
    switch (entry.outcome) {
      case "missed":
        return "missed";
      case "busy":
        return "busy_incoming";
      case "answered_elsewhere":
        return "answered_elsewhere";
      case "failed":
        return "failed";
      default:
        return null;
    }
  }
  switch (entry.outcome) {
    case "no_answer":
      return "no_answer";
    case "declined":
      return "declined";
    case "declined_try_later":
      return "declined_try_later";
    case "busy":
      return "busy";
    case "unavailable":
      return "unavailable";
    case "failed":
      return "failed";
    default:
      return null;
  }
}

/**
 * Who speaks in call `callId` as one key, the accounts in order and comma-joined, so a repeated
 * speaking set changes nothing a view holds: `""` for nobody, and for a set of another call.
 */
export function dmCallSpeakingKey(speakers: DmCallSpeakers, callId: string): string {
  if (speakers.callId !== callId) return "";
  return speakers.speakers
    .map((speaker) => speaker.accountId)
    .sort()
    .join(",");
}
