// Typing in a direct-message conversation: what the composer tells the friend while its user
// types, and who the backend says types. No React, store or bridge calls: plain functions over
// the composer's text and the events of `dm-typing-changed` (`bridge/dmTypingBridge.ts`).
//
// Sending. `send(true)` goes out on input, at most every four seconds, and `send(false)` when
// the user sends, leaves the box (blur), clears it or leaves the conversation. The backend
// writes a start at most every three seconds (a start inside that answers `coalesced` and goes
// nowhere) and the friend's device drops it six seconds after the last, so four seconds neither
// wastes a signal nor lets the line blink. A stop is always written. A start that lands right
// after a stop (the next message typed at once) falls inside the three seconds and is coalesced:
// the sender asks again on the input after a second, until one goes through. A signal is never
// retried or reported when it fails: typing is ephemeral and the next input tries again. Calls
// go out one at a time, in the order they were made, so a stop can never overtake the signal it
// ends.
//
// Showing. The backend sends one event whenever a friend starts or stops appearing to type (it
// ends a friend six seconds after their last signal and sends that change itself, so the UI
// never ends a typer on a timer of its own), and a `reset` whenever the account, session,
// network or typing owner changes, which ends everyone. An event carries its binding; events
// of one emitter arrive in order, so the newest binding is the current one and a change of
// binding ends the typers of the old one.

import type { DmTypingChanged, DmTypingOutcome } from "../../bridge/dmTypingBridge";

/** How often a composer may repeat its typing signal (the backend writes one every three). */
export const DM_TYPING_SIGNAL_INTERVAL_MS = 4_000;

/** How soon after a coalesced start the next input asks again. */
export const DM_TYPING_RETRY_MS = 1_000;

export interface DmTypingSenderDependencies {
  /** Tells the friend this device types (`true`) or stopped (`false`). */
  send(typing: boolean): Promise<DmTypingOutcome>;
  /** A monotonic clock in milliseconds. */
  now(): number;
}

/** One conversation composer's outgoing typing signals. */
export interface DmTypingSender {
  /** The user changed the composer's text (never a text the app set itself). */
  input(text: string): void;
  /** The user sent, left the box or left the conversation: a running signal ends now. */
  stop(): void;
  /**
   * Whether this device signals typing at all (the user's typing indicator choice). Where not, a
   * signal running ends and input is ignored until it is true again. False at the start.
   */
  setEnabled(enabled: boolean): void;
}

export function createDmTypingSender({ send, now }: DmTypingSenderDependencies): DmTypingSender {
  let enabled = false;
  let typing = false;
  let lastSignalMs = 0;
  const waiting: boolean[] = [];
  let running = false;

  function pump(): void {
    if (running) return;
    const next = waiting.shift();
    if (next === undefined) return;
    running = true;
    let done: Promise<DmTypingOutcome | void>;
    try {
      done = send(next);
    } catch {
      done = Promise.resolve();
    }
    void Promise.resolve(done)
      .then(
        (outcome) => {
          // The backend swallowed this start (it came right after a stop): ask again soon.
          if (next && outcome === "coalesced" && typing) {
            lastSignalMs = now() - DM_TYPING_SIGNAL_INTERVAL_MS + DM_TYPING_RETRY_MS;
          }
        },
        () => undefined,
      )
      .then(() => {
        running = false;
        pump();
      });
  }

  function enqueue(value: boolean): void {
    // A repeat of the call still waiting adds nothing.
    if (waiting[waiting.length - 1] !== value) waiting.push(value);
    pump();
  }

  function stop(): void {
    if (!typing) return;
    typing = false;
    enqueue(false);
  }

  return {
    input(text) {
      if (!enabled) return;
      if (text.trim().length === 0) {
        stop();
        return;
      }
      const at = now();
      if (typing && at - lastSignalMs < DM_TYPING_SIGNAL_INTERVAL_MS) return;
      typing = true;
      lastSignalMs = at;
      enqueue(true);
    },
    stop,
    setEnabled(next) {
      enabled = next;
      if (!next) stop();
    },
  };
}

/** The identity of what an event belongs to; a screen holds one at a time. */
export interface DmTypingBinding {
  accountId: string;
  sessionId: string;
  networkGeneration: string;
  typingGeneration: string;
}

/** Who types now, and the binding that says so. */
export interface DmTypingState {
  /** `null` before the first event, and while no account has a running typing owner. */
  binding: DmTypingBinding | null;
  /** The friends who appear to type, by account id. */
  typers: ReadonlySet<string>;
}

export const NO_DM_TYPING: DmTypingState = { binding: null, typers: new Set() };

function bindingOf(event: DmTypingChanged): DmTypingBinding | null {
  if (event.accountId === null || event.typingGeneration === null) return null;
  return {
    accountId: event.accountId,
    sessionId: event.sessionId,
    networkGeneration: event.networkGeneration,
    typingGeneration: event.typingGeneration,
  };
}

function sameBinding(a: DmTypingBinding | null, b: DmTypingBinding): boolean {
  return (
    a !== null &&
    a.accountId === b.accountId &&
    a.sessionId === b.sessionId &&
    a.networkGeneration === b.networkGeneration &&
    a.typingGeneration === b.typingGeneration
  );
}

/** The state after one event (pure); the same state when the event changes nothing. */
export function reduceDmTyping(state: DmTypingState, event: DmTypingChanged): DmTypingState {
  const binding = bindingOf(event);
  if (binding === null) return NO_DM_TYPING;
  const current = sameBinding(state.binding, binding);
  const peer = event.peerAccountId;
  if (event.reset || peer === null) {
    return current && state.typers.size === 0 ? state : { binding, typers: new Set() };
  }
  const typers = new Set(current ? state.typers : []);
  if (current && typers.has(peer) === event.active) return state;
  if (event.active) typers.add(peer);
  else typers.delete(peer);
  return { binding, typers };
}

/** Whether `peerAccountId` appears to type to `accountId`, the account the screen is for. */
export function isDmPeerTyping(
  state: DmTypingState,
  accountId: string,
  peerAccountId: string,
): boolean {
  return state.binding?.accountId === accountId && state.typers.has(peerAccountId);
}
