// What a locked app shows of a call (test round 1, T30): an incoming call rings as "Incoming call"
// and nothing else, never who is calling; answering it asks for the password first; a call already
// running keeps running behind the lock, and the lock screen offers a small "In a call" chip with
// Mute and Hang up, again without a name or a place. The call itself is the DM call store's and
// the voice store's; this reads their state and decides what the lock screen may say.
//
// Pure of React, stores and bridge calls: the state comes in as arguments, so the tests walk every
// combination.

import type { DmCallState } from "../../bridge/dmCallsBridge";
import type { ScopedVoiceState } from "../../bridge/scopedVoiceBridge";
import { dmCallHasControls, dmCallRing } from "../messages/calls/dmCallModel";

export interface LockedCalls {
  /** A ring nobody answered here: only that it rings shows. */
  ring: { callId: string; video: boolean } | null;
  /** The call this device is in, a voice channel or a DM call, with nothing that names it. */
  held: { kind: "voice" | "dm"; muted: boolean } | null;
}

/**
 * The calls as the lock screen shows them. A voice channel joined is the held call; else a DM call
 * that has media (every phase but an unanswered ring). A ring can show beside either.
 */
export function lockedCalls(voice: ScopedVoiceState | null, dm: DmCallState): LockedCalls {
  const ring = dmCallRing(dm);
  const channel = voice?.channel ?? null;
  const held: LockedCalls["held"] =
    channel !== null
      ? { kind: "voice", muted: channel.muted }
      : dmCallHasControls(dm)
        ? { kind: "dm", muted: dm.muted }
        : null;
  return { ring: ring === null ? null : { callId: ring.callId, video: ring.video }, held };
}

/** The ring the person pressed Accept on while locked, answered once the password unlocks the app. */
export interface AnswerAfterUnlock {
  /** The call to answer after the unlock; `null` when none was asked for. */
  current(): string | null;
  /** Accept was pressed on this ring. */
  request(callId: string, video: boolean): void;
  video(): boolean;
  /** Drops the request (the ring ended, another rang, or the lock screen was left). */
  cancel(): void;
  subscribe(listener: () => void): () => void;
}

export function createAnswerAfterUnlock(): AnswerAfterUnlock {
  let callId: string | null = null;
  let video = false;
  const listeners = new Set<() => void>();
  function set(next: string | null) {
    if (next === callId) return;
    callId = next;
    for (const listener of [...listeners]) listener();
  }
  return {
    current: () => callId,
    request: (id, shown) => { video = shown; set(id); },
    video: () => video,
    cancel: () => { video = false; set(null); },
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
}

/** What became of a request while locked: kept, or dropped because its ring is no longer the one ringing. */
export type AnswerRequestState = "none" | "kept" | "dropped";

/**
 * Keeps the request honest while locked: a request for a ring that is not the one ringing any more
 * (it ended, or another call rang meanwhile) is dropped, so the unlock never answers a call the
 * person did not press Accept on, and the lock screen can say that call ended.
 */
export function keepAnswerRequest(
  answer: AnswerAfterUnlock,
  ring: LockedCalls["ring"],
): AnswerRequestState {
  const asked = answer.current();
  if (asked === null) return "none";
  if (ring?.callId === asked) return "kept";
  answer.cancel();
  return "dropped";
}

/**
 * The unlock happened: answers the ring the person pressed Accept on. The request is taken first,
 * so a second unlock event never answers twice; `accept` plans again from the state as it is now,
 * so a ring that ended in the moment between is told ("That call ended before you could answer"),
 * not answered.
 */
export function runAnswerAfterUnlock(
  answer: AnswerAfterUnlock,
  accept: (callId: string, video: boolean) => void,
): boolean {
  const asked = answer.current();
  if (asked === null) return false;
  const video = answer.video();
  answer.cancel();
  accept(asked, video);
  return true;
}

/** What this device sends now (issue #133): the screen (a share, Go Live) or the camera. */
export type LiveStream = "screen" | "camera" | null;

/** Whether this device is live: in a call, or sending its screen or camera. */
export interface LiveOnDevice {
  inCall: boolean;
  stream: LiveStream;
}

/**
 * This device's live state, from the call stores and the share: the held call `lockedCalls` names,
 * and the share the controller runs (any phase but idle) or the backend still reports as live.
 */
export function liveOnDevice(
  voice: ScopedVoiceState | null,
  dm: DmCallState,
  share: { phase: string; surface: string | null },
  backendLive: boolean,
): LiveOnDevice {
  const stream: LiveStream =
    share.phase !== "idle" ? (share.surface === "camera" ? "camera" : "screen")
      : backendLive ? "screen" : null;
  return { inCall: lockedCalls(voice, dm).held !== null, stream };
}

/** The idle lock waits while this is true. */
export function isLive(live: LiveOnDevice): boolean {
  return live.inCall || live.stream !== null;
}
