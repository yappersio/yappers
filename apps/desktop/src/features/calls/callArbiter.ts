// The one-call arbiter (test round 1, wave 3; decision 2026-09-29: "when joining another call while
// in one, end the current call or ask for confirmation, then act"). This device is in one call
// at a time: a Space voice channel or a DM call. Every way of starting one -- joining a voice
// channel, calling a friend, accepting a ring -- goes through `run`, which reads the voice
// session and the DM call, and follows the table of `docs/design/dm-calls.md`:
//
//   - moving between voice channels is not a new call: the join itself is the move;
//   - a ring that shows holds nothing: a join goes on and the ring keeps ringing; accepting it
//     while in a voice channel leaves the channel first, without asking (the card says so);
//   - everything else that is in the way (a DM call in any phase, a voice channel when calling,
//     a ring when calling someone else) is ended first, after the shared confirm names it;
//   - this device's own screen share (`docs/design/screen-share.md`, "Edge cases") goes with the
//     call it is in, and it is asked about like the call: moving to another voice channel while
//     sharing asks "Moving stops your stream. Move to <channel>?", and every question that ends
//     the call the share is in says the stream stops too. The share is stopped before the call
//     leaves, so it ends as the person's own stop.
//
// It waits for each ending to finish before it acts, and it plans again at confirm time, from the
// state as it is then: a call that ended meanwhile is simply not ended, a different call that took
// its place was not asked about and stops the action. One arbitration runs at a time; a second
// one meanwhile is ignored (its control is disabled while it is pending).
//
// An action that asked its own question and only needs calls ended -- leaving a Space, blocking
// a friend -- ends them through `end` (`CallEnder`, `callImpact.ts`).
//
// Everything it touches comes in through `CallArbiterEnv` and the per-run `VoiceSide`, so the
// tests run it on fakes; `callArbiterRuntime.ts` wires the real stores.

import type { DmCall, DmCallState } from "../../bridge/dmCallsBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import type { ScopedVoiceState } from "../../bridge/scopedVoiceBridge";
import type { MessageCatalog } from "../../i18n/types";
import type { ConfirmRequest, ConfirmResult } from "../../shared/ui/overlay/confirmQueue";
import { dmCallHoldsSlot, dmCallStage, isRingingOut } from "../messages/calls/dmCallModel";

import { callErrorMessage } from "./callErrors";

/** How long an ending DM call may take to leave its slot before the arbiter gives up on it. */
export const CALL_END_TIMEOUT_MS = 5_000;

export interface VoiceSlot {
  kind: "voice";
  spaceId: string;
  channelId: string;
}

/** A DM call that holds the slot (any phase but an unanswered ring). */
export interface DmSlot {
  kind: "dm";
  callId: string;
  peerAccountId: string;
  ringingOut: boolean;
}

/** A ring that shows here and holds nothing. */
export interface RingSlot {
  kind: "ring";
  callId: string;
  peerAccountId: string;
}

/** This device's own screen share, live or starting: it goes with the call it is in. */
export interface ShareSlot {
  kind: "share";
}

export type CallSlot = VoiceSlot | DmSlot | RingSlot | ShareSlot;

export type CallIntent =
  | { kind: "joinVoice"; spaceId: string; channelId: string }
  | { kind: "startDm"; peerAccountId: string }
  | { kind: "acceptDm"; callId: string };

export type CallPlan =
  /** Nothing is in the way. */
  | { kind: "go" }
  /** The device is there already: the same channel, or a call with that friend. */
  | { kind: "same" }
  /** The ring to accept is not there any more. */
  | { kind: "gone" }
  /** These are ended first, without asking (accepting a ring). */
  | { kind: "end"; ends: CallSlot[] }
  /** These are ended first, once the shared confirm names them. */
  | { kind: "ask"; ends: CallSlot[] };

function voiceSlotOf(voice: ScopedVoiceState | null): VoiceSlot | null {
  const channel = voice?.channel ?? null;
  return channel === null
    ? null
    : { kind: "voice", spaceId: channel.spaceId, channelId: channel.channelId };
}

/** The call that holds this device's slot, else `null`. */
export function dmSlotOf(call: DmCall | null): DmSlot | null {
  if (call === null || !dmCallHoldsSlot(call)) return null;
  return {
    kind: "dm",
    callId: call.callId,
    peerAccountId: call.peerAccountId,
    ringingOut: isRingingOut(dmCallStage(call)),
  };
}

/** The ring that shows and holds nothing, else `null`. */
export function ringSlotOf(call: DmCall | null): RingSlot | null {
  if (call === null || dmCallHoldsSlot(call)) return null;
  return { kind: "ring", callId: call.callId, peerAccountId: call.peerAccountId };
}

/**
 * What `intent` finds in the way, from the voice session, the DM call and the screen share as they
 * are now. `sharing`: this device's share is live or starting; it is stopped first wherever the
 * call it is in is ended, and by itself when a voice join only moves to another channel.
 */
export function planCall(
  intent: CallIntent,
  voice: ScopedVoiceState | null,
  dm: DmCallState,
  sharing: boolean,
): CallPlan {
  const inVoice = voiceSlotOf(voice);
  const held = dmSlotOf(dm.call);
  const ring = ringSlotOf(dm.call);
  const stream: ShareSlot = { kind: "share" };
  // The call the share is in ends: the share is stopped before it.
  const stopping = (ends: CallSlot[]): CallSlot[] => (sharing ? [stream, ...ends] : ends);
  switch (intent.kind) {
    case "joinVoice":
      if (held !== null) return { kind: "ask", ends: stopping([held]) };
      if (inVoice?.spaceId === intent.spaceId && inVoice.channelId === intent.channelId) {
        return { kind: "same" };
      }
      // A move between channels stops the stream; a join while a ring goes on ringing does not.
      return sharing && inVoice !== null ? { kind: "ask", ends: [stream] } : { kind: "go" };
    case "startDm": {
      if (held !== null) {
        return held.peerAccountId === intent.peerAccountId
          ? { kind: "same" }
          : { kind: "ask", ends: stopping([held]) };
      }
      if (ring?.peerAccountId === intent.peerAccountId) return { kind: "same" };
      const ends = [inVoice, ring].filter((slot): slot is VoiceSlot | RingSlot => slot !== null);
      if (ends.length === 0) return { kind: "go" };
      return { kind: "ask", ends: inVoice === null ? ends : stopping(ends) };
    }
    case "acceptDm":
      if (ring === null || ring.callId !== intent.callId) return { kind: "gone" };
      return inVoice === null ? { kind: "go" } : { kind: "end", ends: stopping([inVoice]) };
  }
}

function sameSlot(left: CallSlot, right: CallSlot): boolean {
  switch (left.kind) {
    case "share":
      return right.kind === "share";
    case "voice":
      return (
        right.kind === "voice" &&
        left.spaceId === right.spaceId &&
        left.channelId === right.channelId
      );
    case "dm":
    case "ring":
      return (right.kind === "dm" || right.kind === "ring") && left.callId === right.callId;
  }
}

/** Whether every slot `plan` would end is one the person was asked about. */
function covers(asked: readonly CallSlot[], plan: CallPlan): boolean {
  if (plan.kind !== "ask" && plan.kind !== "end") return true;
  return plan.ends.every((end) => asked.some((slot) => sameSlot(slot, end)));
}

// -- The words of the question -----------------------------------------------------------------

/** The names the question uses. */
export interface CallNames {
  peer(accountId: string): string;
  /** A voice channel's name, `null` while this device does not know it. */
  channel(spaceId: string, channelId: string): string | null;
}

export interface CallQuestion {
  title: string;
  description: string;
  confirmLabel: string;
}

/**
 * The question that names `ends` and what the person is about to do (pure). A stream that stops
 * with the call is said in the description; a move that only stops the stream is asked as that.
 */
export function callQuestion(
  text: MessageCatalog["calls"],
  intent: CallIntent,
  ends: readonly CallSlot[],
  names: CallNames,
): CallQuestion {
  const calls = ends.filter((slot) => slot.kind !== "share");
  if (calls.length === ends.length) return callEndQuestion(text, intent, calls, names);
  if (calls.length === 0 && intent.kind === "joinVoice") {
    const target = names.channel(intent.spaceId, intent.channelId) ?? text.unknownChannel;
    return {
      title: text.askStopStreamAndMove(target),
      description: text.askDescriptionStopStream,
      confirmLabel: text.confirmStopStreamAndMove,
    };
  }
  const question = callEndQuestion(text, intent, calls, names);
  return { ...question, description: `${question.description} ${text.askAlsoStopsStream}` };
}

function callEndQuestion(
  text: MessageCatalog["calls"],
  intent: CallIntent,
  ends: readonly CallSlot[],
  names: CallNames,
): CallQuestion {
  const channelName = (slot: VoiceSlot) =>
    names.channel(slot.spaceId, slot.channelId) ?? text.unknownChannel;
  const voice = ends.find((slot): slot is VoiceSlot => slot.kind === "voice");
  const dm = ends.find((slot): slot is DmSlot => slot.kind === "dm");
  const ring = ends.find((slot): slot is RingSlot => slot.kind === "ring");
  if (dm !== undefined) {
    const current = names.peer(dm.peerAccountId);
    if (intent.kind === "joinVoice") {
      const target = names.channel(intent.spaceId, intent.channelId) ?? text.unknownChannel;
      return dm.ringingOut
        ? {
            title: text.askCancelAndJoin(current, target),
            description: text.askDescriptionCancel(current),
            confirmLabel: text.confirmCancelAndJoin,
          }
        : {
            title: text.askHangUpAndJoin(current, target),
            description: text.askDescriptionHangUp(current),
            confirmLabel: text.confirmHangUpAndJoin,
          };
    }
    const callee = intent.kind === "startDm" ? names.peer(intent.peerAccountId) : "";
    return dm.ringingOut
      ? {
          title: text.askCancelAndCall(current, callee),
          description: text.askDescriptionCancel(current),
          confirmLabel: text.confirmCancelAndCall,
        }
      : {
          title: text.askHangUpAndCall(current, callee),
          description: text.askDescriptionHangUp(current),
          confirmLabel: text.confirmHangUpAndCall,
        };
  }
  const callee = intent.kind === "startDm" ? names.peer(intent.peerAccountId) : "";
  if (voice !== undefined && ring !== undefined) {
    const caller = names.peer(ring.peerAccountId);
    return {
      title: text.askLeaveDeclineAndCall(channelName(voice), caller, callee),
      description: text.askDescriptionLeaveDecline(channelName(voice), caller),
      confirmLabel: text.confirmLeaveDeclineAndCall,
    };
  }
  if (ring !== undefined) {
    const caller = names.peer(ring.peerAccountId);
    return {
      title: text.askDeclineAndCall(caller, callee),
      description: text.askDescriptionDecline(caller),
      confirmLabel: text.confirmDeclineAndCall,
    };
  }
  const left = voice === undefined ? text.unknownChannel : channelName(voice);
  return {
    title: text.askLeaveAndCall(left, callee),
    description: text.askDescriptionLeave(left),
    confirmLabel: text.confirmLeaveAndCall,
  };
}

// -- The arbiter -------------------------------------------------------------------------------

/** The DM call as the arbiter reaches it. */
export interface DmSide {
  read(): DmCallState;
  subscribe(listener: () => void): () => void;
  /** Hangs up (declines a ring); the call itself ends a moment after the backend answered. */
  hangUp(callId: string): Promise<void>;
}

/** The voice session as one arbitration reaches it. */
export interface VoiceSide {
  read(): ScopedVoiceState | null;
  /** A voice command is in flight; it must finish before a channel can be left. */
  busy(): boolean;
  subscribe(listener: () => void): () => void;
  /**
   * Leaves the channel; whether it is left. Only the DM intents use it: a voice join moves, it
   * never leaves first.
   */
  leave(): Promise<boolean>;
}

/** This device's screen share as one arbitration reaches it. */
export interface ShareSide {
  /** Whether the share is live or starting: a picker that is still open is not a share yet. */
  sharing(): boolean;
  /** Whether the source picker is open for a share that has not started. */
  picking(): boolean;
  subscribe(listener: () => void): () => void;
  /** Stops the share, or takes back an open picker. */
  stop(): Promise<void>;
}

export interface CallArbiterEnv {
  dm: DmSide;
  share: ShareSide;
  names: CallNames;
  messages(): MessageCatalog;
  confirm<R>(request: ConfirmRequest<R>): Promise<ConfirmResult<R>>;
  /** A quiet notice (a toast). */
  notify(notice: { tone: "info" | "warning"; title: string }): void;
}

export type ArbiterResult<T> =
  | { status: "done"; value: T }
  /** Already there: the same channel, or a call with that friend. */
  | { status: "noop" }
  /** The question was declined, or the calls changed under it; a notice says so if it matters. */
  | { status: "cancelled" }
  /** The ending call did not leave its slot; a notice says so. */
  | { status: "failed" }
  /** Another arbitration is running. */
  | { status: "ignored" };

export interface CallArbiter {
  /**
   * Makes room for `intent`, asking first when the table says so, then runs `act`. `act` may
   * throw: its error is not the arbiter's (in the confirm it shows in the dialog, otherwise it
   * reaches the caller as thrown).
   */
  run<T>(intent: CallIntent, voice: VoiceSide, act: () => Promise<T>, current?: () => boolean): Promise<ArbiterResult<T>>;
}

/** What the arbiter also does: ends calls for an action whose own question named them already. */
export interface CallEnder {
  /**
   * Ends `ends`, in order and each to its end (leaving or deleting a Space in whose channel the
   * device is, blocking a friend it is talking to; `callImpact.ts`). `false`: one of them did not
   * end in time, and the action must not go on.
   */
  end(ends: readonly CallSlot[], voice: VoiceSide): Promise<boolean>;
}

/** Resolves `true` once `done()` holds, `false` if it still does not after `timeoutMs`. */
function waitUntil(
  done: () => boolean,
  subscribe: (listener: () => void) => () => void,
  timeoutMs: number,
): Promise<boolean> {
  if (done()) return Promise.resolve(true);
  return new Promise((resolve) => {
    let stop = () => {};
    const timer = setTimeout(() => {
      stop();
      resolve(done());
    }, timeoutMs);
    stop = subscribe(() => {
      if (!done()) return;
      clearTimeout(timer);
      stop();
      resolve(true);
    });
  });
}

export function createCallArbiter(env: CallArbiterEnv): CallArbiter & CallEnder {
  let running = false;

  async function endSlot(slot: CallSlot, voice: VoiceSide, current: () => boolean): Promise<boolean> {
    if (!current()) return false;
    if (slot.kind === "share") {
      if (env.share.sharing()) await env.share.stop();
      const ended = await waitUntil(() => !current() || !env.share.sharing(), env.share.subscribe, CALL_END_TIMEOUT_MS);
      return current() && ended;
    }
    if (slot.kind === "voice") {
      // A command in flight (a mute, a move) finishes first: it would refuse the leave.
      if (!(await waitUntil(() => !current() || !voice.busy(), voice.subscribe, CALL_END_TIMEOUT_MS)) || !current()) {
        return false;
      }
      const left = voice.read()?.channel == null || (await voice.leave());
      return current() && left;
    }
    const gone = () => env.dm.read().call?.callId !== slot.callId;
    if (!gone()) {
      try {
        await env.dm.hangUp(slot.callId);
      } catch {
        return false;
      }
    }
    const ended = await waitUntil(() => !current() || gone(), env.dm.subscribe, CALL_END_TIMEOUT_MS);
    return current() && ended;
  }

  async function endSlots(ends: readonly CallSlot[], voice: VoiceSide, current: () => boolean = () => true): Promise<boolean> {
    for (const slot of ends) {
      if (!(await endSlot(slot, voice, current))) return false;
    }
    return true;
  }

  const plan = (intent: CallIntent, voice: VoiceSide) =>
    planCall(intent, voice.read(), env.dm.read(), env.share.sharing());

  async function ask<T>(
    intent: CallIntent,
    voice: VoiceSide,
    asked: CallSlot[],
    act: () => Promise<T>,
    owned: () => boolean,
  ): Promise<ArbiterResult<T>> {
    const text = env.messages().calls;
    const question = callQuestion(text, intent, asked, env.names);
    const result = await env.confirm<{ value: T } | null>({
      title: question.title,
      description: question.description,
      confirmLabel: question.confirmLabel,
      tone: "neutral",
      target: {
        key: `call:${JSON.stringify(intent)}`,
        isCurrent: () => owned() && covers(asked, plan(intent, voice)),
        invalidatedMessage: text.askChanged,
      },
      // The state is read again now: what already ended is not ended, and a slot the person
      // was not asked about stops the action.
      action: async () => {
        if (!owned()) return { ok: false, message: text.askChanged };
        const current = plan(intent, voice);
        if (!covers(asked, current)) return { ok: false, message: text.askChanged };
        if (current.kind === "same") return { ok: true, value: null };
        if (current.kind === "gone") return { ok: false, message: text.ringGone };
        const ends = current.kind === "ask" || current.kind === "end" ? current.ends : [];
        if (!(await endSlots(ends, voice, owned))) return { ok: false, message: owned() ? text.endFailed : text.askChanged };
        if (!owned()) return { ok: false, message: text.askChanged };
        try {
          return { ok: true, value: { value: await act() } };
        } catch (error) {
          return { ok: false, message: callErrorMessage(env.messages(), commandErrorCode(error)) };
        }
      },
    });
    if (result.status !== "confirmed") return { status: "cancelled" };
    return result.value === undefined || result.value === null
      ? { status: "noop" }
      : { status: "done", value: result.value.value };
  }

  async function arbitrate<T>(
    intent: CallIntent,
    voice: VoiceSide,
    act: () => Promise<T>,
    current: () => boolean,
  ): Promise<ArbiterResult<T>> {
    const text = env.messages().calls;
    if (!current()) return { status: "cancelled" };
    const first = plan(intent, voice);
    switch (first.kind) {
      case "same":
        return { status: "noop" };
      case "gone":
        env.notify({ tone: "info", title: text.ringGone });
        return { status: "cancelled" };
      case "go":
        return { status: "done", value: await act() };
      case "ask":
        return ask(intent, voice, first.ends, act, current);
      case "end": {
        if (!(await endSlots(first.ends, voice, current))) {
          if (!current()) return { status: "cancelled" };
          env.notify({ tone: "warning", title: text.endFailed });
          return { status: "failed" };
        }
        // The ring may have ended, or the calls changed, while the channel was left.
        if (!current()) return { status: "cancelled" };
        const after = plan(intent, voice);
        if (after.kind !== "go") {
          env.notify({
            tone: "info",
            title: after.kind === "gone" ? text.ringGone : text.askChanged,
          });
          return { status: "cancelled" };
        }
        return { status: "done", value: await act() };
      }
    }
  }

  return {
    async run(intent, voice, act, current = () => true) {
      if (running) return { status: "ignored" };
      running = true;
      try {
        // A picker still open belongs to the call being left: it is taken back as the action runs.
        const action = () => {
          if (current() && env.share.picking()) void env.share.stop();
          return act();
        };
        return await arbitrate(intent, voice, action, current);
      } finally {
        running = false;
      }
    },
    end: (ends, voice) => endSlots(ends, voice),
  };
}
