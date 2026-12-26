import { describe, expect, it, vi } from "vitest";

import type { DmCall, DmCallState } from "../../bridge/dmCallsBridge";
import type { ScopedVoiceState } from "../../bridge/scopedVoiceBridge";
import {
  createAnswerAfterUnlock,
  isLive,
  keepAnswerRequest,
  liveOnDevice,
  lockedCalls,
  runAnswerAfterUnlock,
} from "./lockedCalls";

const PEER = "a".repeat(64);

function call(overrides: Partial<DmCall> = {}): DmCall {
  return {
    callId: "call-1",
    peerAccountId: PEER,
    video: false,
    direction: "incoming",
    phase: "ringing",
    startedAtMs: 1,
    connectedAtMs: null,
    peerRinging: false,
    ...overrides,
  };
}

function dm(overrides: Partial<DmCallState> = {}): DmCallState {
  return { cameraOnAccept: false, owner: null, call: null, permissionPending: false,
    permissionDenied: false, mediaActive: false, mediaError: null,
    deviceState: null, muted: false, deafened: false, ...overrides };
}

function voice(muted = false): ScopedVoiceState {
  return {
    channel: { joinId: "1".repeat(32), video: false, canShare: true,
      spaceId: "space-1", channelId: "channel-1", muted, deafened: false },
    mediaActive: true,
    mediaError: null,
    deviceState: "ready",
    pushToTalk: false,
    transmitHeld: false,
    inputDeviceId: null,
    outputDeviceId: null,
    aiNoiseSuppression: false,
    inputSensitivity: 0,
    systemEcho: null,
    call: { forwarded: false, relayingFor: 0, notice: null },
  };
}

describe("what a locked app shows of the calls", () => {
  it("shows nothing when there is no call", () => {
    expect(lockedCalls(null, dm())).toEqual({ ring: null, held: null });
  });

  it("shows a ring as its id and nothing else: never who is calling", () => {
    const shown = lockedCalls(null, dm({ call: call() }));
    expect(shown).toEqual({ ring: { callId: "call-1", video: false }, held: null });
    expect(JSON.stringify(shown)).not.toContain(PEER);
  });

  it("holds a call running in a voice channel, with its mute, and no channel or Space", () => {
    const shown = lockedCalls(voice(true), dm());
    expect(shown).toEqual({ ring: null, held: { kind: "voice", muted: true } });
    expect(JSON.stringify(shown)).not.toContain("space-1");
    expect(JSON.stringify(shown)).not.toContain("channel-1");
  });

  it("holds a DM call that has media, and one still ringing out", () => {
    const talking = call({ direction: "outgoing", phase: "in_call" });
    expect(lockedCalls(null, dm({ call: talking, muted: true }))).toEqual({
      ring: null,
      held: { kind: "dm", muted: true },
    });
    const ringingOut = call({ direction: "outgoing", phase: "ringing" });
    expect(lockedCalls(null, dm({ call: ringingOut })).held).toEqual({ kind: "dm", muted: false });
  });

  it("shows a ring beside a call in progress; the voice channel is the held call", () => {
    const shown = lockedCalls(voice(), dm({ call: call() }));
    expect(shown.ring).toEqual({ callId: "call-1", video: false });
    expect(shown.held).toEqual({ kind: "voice", muted: false });
  });

  it("holds an accepted incoming call as a call in progress, not a ring", () => {
    const accepted = call({ direction: "incoming", phase: "connecting" });
    const shown = lockedCalls(null, dm({ call: accepted }));
    expect(shown.ring).toBeNull();
    expect(shown.held).toEqual({ kind: "dm", muted: false });
  });
});

describe("answering a ring from the lock screen", () => {
  it("keeps the request while its ring still rings", () => {
    const answer = createAnswerAfterUnlock();
    expect(keepAnswerRequest(answer, { callId: "call-1", video: false })).toBe("none");
    answer.request("call-1", false);
    expect(keepAnswerRequest(answer, { callId: "call-1", video: false })).toBe("kept");
    expect(answer.current()).toBe("call-1");
  });

  it("drops it when the ring ended, or another call rang in its place", () => {
    const answer = createAnswerAfterUnlock();
    answer.request("call-1", false);
    expect(keepAnswerRequest(answer, null)).toBe("dropped");
    expect(answer.current()).toBeNull();
    answer.request("call-1", false);
    expect(keepAnswerRequest(answer, { callId: "call-2", video: false })).toBe("dropped");
    expect(answer.current()).toBeNull();
  });

  it("answers the ring once the app is unlocked, and only once", () => {
    const answer = createAnswerAfterUnlock();
    const accept = vi.fn();
    answer.request("call-1", false);
    expect(runAnswerAfterUnlock(answer, accept)).toBe(true);
    expect(accept).toHaveBeenCalledExactlyOnceWith("call-1", false);
    // A second unlock event finds nothing to answer.
    expect(runAnswerAfterUnlock(answer, accept)).toBe(false);
    expect(accept).toHaveBeenCalledTimes(1);
  });

  it("answers nothing when Accept was never pressed", () => {
    const answer = createAnswerAfterUnlock();
    const accept = vi.fn();
    expect(runAnswerAfterUnlock(answer, accept)).toBe(false);
    expect(accept).not.toHaveBeenCalled();
  });

  it("forgets a request the person withdrew (Decline), so the unlock answers nothing", () => {
    const answer = createAnswerAfterUnlock();
    const accept = vi.fn();
    answer.request("call-1", false);
    answer.cancel();
    expect(runAnswerAfterUnlock(answer, accept)).toBe(false);
    expect(accept).not.toHaveBeenCalled();
  });

  it("tells its listeners a change, not a repeat", () => {
    const answer = createAnswerAfterUnlock();
    const listener = vi.fn();
    const stop = answer.subscribe(listener);
    answer.request("call-1", false);
    answer.request("call-1", false);
    answer.cancel();
    answer.cancel();
    expect(listener).toHaveBeenCalledTimes(2);
    stop();
    answer.request("call-2", false);
    expect(listener).toHaveBeenCalledTimes(2);
  });

  it("keeps the video disclosure across unlock, never into a later request", () => {
    const answer = createAnswerAfterUnlock();
    const accept = vi.fn();
    answer.request("video", true);
    runAnswerAfterUnlock(answer, accept);
    expect(accept).toHaveBeenCalledWith("video", true);
    expect(answer.video()).toBe(false);
    answer.request("voice", false);
    runAnswerAfterUnlock(answer, accept);
    expect(accept).toHaveBeenLastCalledWith("voice", false);
  });
});

describe("whether this device is live (issue #133)", () => {
  const idle = { phase: "idle", surface: null };

  it("is not live with no call and no share; an unanswered ring is not a call", () => {
    expect(liveOnDevice(null, dm(), idle, false)).toEqual({ inCall: false, stream: null });
    expect(isLive(liveOnDevice(null, dm({ call: call() }), idle, false))).toBe(false);
  });

  it("is live in a voice channel or a DM call", () => {
    expect(liveOnDevice(voice(), dm(), idle, false)).toEqual({ inCall: true, stream: null });
    const talking = call({ direction: "outgoing", phase: "in_call" });
    expect(isLive(liveOnDevice(null, dm({ call: talking }), idle, false))).toBe(true);
  });

  it("names the stream: a screen or Go Live, the camera, or a share only the backend still reports", () => {
    expect(liveOnDevice(voice(), dm(), { phase: "live", surface: "screen" }, true).stream).toBe("screen");
    expect(liveOnDevice(voice(), dm(), { phase: "starting", surface: "camera" }, false).stream).toBe("camera");
    expect(liveOnDevice(null, dm(), idle, true)).toEqual({ inCall: false, stream: "screen" });
    expect(isLive({ inCall: false, stream: "camera" })).toBe(true);
  });
});
