import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  DM_CALL_CHANGED_EVENT,
  DM_CALL_ENDED_EVENT,
  DM_CALL_ERROR_CODES,
  DM_CALL_INCOMING_EVENT,
  DM_CALL_SPEAKING_EVENT,
  dmCallAccept,
  dmCallAcceptPermission,
  dmCallDecline,
  dmCallHangUp,
  dmCallLog,
  dmCallSetFlags,
  dmCallSpeakers,
  dmCallStart,
  dmCallState,
  listenForDmCallChanges,
  listenForDmCallEnded,
  listenForDmCallIncoming,
  listenForDmCallSpeaking,
} from "./dmCallsBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
}));

const PEER_ACCOUNT_ID = "5".repeat(64);
const CALL_ID = "a".repeat(32);
const owner = { accountId: "b".repeat(64), localDeviceId: "c".repeat(64), localDeviceGeneration: 1, callSession: "1" };

const idleState = {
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

const ringingState = {
  owner,
  call: {
    callId: CALL_ID,
    peerAccountId: PEER_ACCOUNT_ID,
    video: false,
    direction: "outgoing",
    phase: "ringing",
    startedAtMs: 1_000,
    connectedAtMs: null,
    peerRinging: true,
  },
  cameraOnAccept: false,
  permissionPending: false,
  permissionDenied: false,
  mediaActive: true,
  mediaError: null,
  deviceState: "ready",
  muted: false,
  deafened: false,
};

const inCallState = {
  ...ringingState,
  call: { ...ringingState.call, direction: "incoming", phase: "in_call", connectedAtMs: 2_000 },
  muted: true,
};
const initiation = { owner, callId: CALL_ID };

const logEntry = {
  callId: CALL_ID,
  peerAccountId: PEER_ACCOUNT_ID,
  video: false,
  direction: "incoming",
  outcome: "completed",
  startedAtMs: 1_000,
  connectedAtMs: 2_000,
  endedAtMs: 62_000,
  durationMs: 60_000,
};

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(listen).mockReset();
});

describe("dmCallStart", () => {
  it("carries a video hint through start and the returned call", async () => {
    const response = { state: { ...ringingState, call: { ...ringingState.call, video: true } },
      initiation };
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(dmCallStart(PEER_ACCOUNT_ID, owner, true)).resolves.toEqual(response);
    expect(invoke).toHaveBeenCalledWith("dm_call_start", {
      peerAccountId: PEER_ACCOUNT_ID, owner, video: true,
    });
  });
  it("passes the friend's account id and returns the ringing state", async () => {
    const response = { state: ringingState, initiation };
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(dmCallStart(PEER_ACCOUNT_ID, owner, false)).resolves.toEqual(response);
    expect(invoke).toHaveBeenCalledWith("dm_call_start", { peerAccountId: PEER_ACCOUNT_ID, owner,
      video: false });
  });

  it("refuses a malformed account id before invoking", async () => {
    await expect(dmCallStart("short", owner, false)).rejects.toThrow("peerAccountId is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });

  it.each([
    ["extra state key", { ...ringingState, extra: true }],
    ["extra call key", { ...ringingState, call: { ...ringingState.call, extra: 1 } }],
    ["unknown phase", { ...ringingState, call: { ...ringingState.call, phase: "dialing" } }],
    ["unknown direction", { ...ringingState, call: { ...ringingState.call, direction: "both" } }],
    ["short call id", { ...ringingState, call: { ...ringingState.call, callId: "a".repeat(30) } }],
    [
      "connected while ringing",
      { ...ringingState, call: { ...ringingState.call, connectedAtMs: 5 } },
    ],
    ["unknown media error", { ...ringingState, mediaError: "on_fire" }],
    ["unknown device state", { ...ringingState, deviceState: "on_fire" }],
    ["undefined device state", { ...ringingState, deviceState: undefined }],
    ["non-boolean muted", { ...ringingState, muted: "no" }],
    ["negative start", { ...ringingState, call: { ...ringingState.call, startedAtMs: -1 } }],
  ])("rejects: %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue({ state: response, initiation });
    await expect(dmCallStart(PEER_ACCOUNT_ID, owner, false)).rejects.toThrow();
  });
  it("requires a matching initiation receipt even when the returned state is already idle", async () => {
    const response = { state: idleState, initiation };
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(dmCallStart(PEER_ACCOUNT_ID, owner, false)).resolves.toEqual(response);
    vi.mocked(invoke).mockResolvedValue({ ...response, initiation: { ...initiation, owner: { ...owner, callSession: "2" } } });
    await expect(dmCallStart(PEER_ACCOUNT_ID, owner, false)).rejects.toThrow();
  });
});

describe("answering a ring", () => {
  it("accepts and declines by call id", async () => {
    vi.mocked(invoke).mockResolvedValue(inCallState);
    await expect(dmCallAccept(CALL_ID, owner, false)).resolves.toEqual(inCallState);
    expect(invoke).toHaveBeenLastCalledWith("dm_call_accept", { callId: CALL_ID, owner,
      video: false });

    vi.mocked(invoke).mockResolvedValue(idleState);
    await expect(dmCallDecline(CALL_ID, owner)).resolves.toEqual(idleState);
    expect(invoke).toHaveBeenLastCalledWith("dm_call_decline", { callId: CALL_ID, owner });
  });

  it("refuses a malformed call id before invoking", async () => {
    await expect(dmCallAccept("A".repeat(32), owner, false)).rejects.toThrow("callId is invalid");
    await expect(dmCallDecline("a".repeat(33), owner)).rejects.toThrow("callId is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("answers the permission step of a native answer", async () => {
    const waiting = { ...inCallState, permissionPending: true, mediaActive: false };
    vi.mocked(invoke).mockResolvedValue(waiting);
    await expect(dmCallAcceptPermission(CALL_ID, owner, true, false)).resolves.toEqual(waiting);
    expect(invoke).toHaveBeenLastCalledWith("dm_call_accept_permission", {
      callId: CALL_ID, owner, granted: true, camera: false,
    });
  });
});

describe("state commands", () => {
  it("hangs up, reads the state and sets the flags", async () => {
    vi.mocked(invoke).mockResolvedValue(idleState);
    await expect(dmCallHangUp(CALL_ID, owner)).resolves.toEqual(idleState);
    expect(invoke).toHaveBeenLastCalledWith("dm_call_hang_up", { callId: CALL_ID, owner });
    await expect(dmCallState()).resolves.toEqual(idleState);
    expect(invoke).toHaveBeenLastCalledWith("dm_call_state");

    vi.mocked(invoke).mockResolvedValue(inCallState);
    await expect(dmCallSetFlags(CALL_ID, true, false, owner)).resolves.toEqual(inCallState);
    expect(invoke).toHaveBeenLastCalledWith("dm_call_set_flags", {
      callId: CALL_ID, owner,
      muted: true,
      deafened: false,
    });
  });

  it("reads who speaks in the call", async () => {
    const speakers = { callId: CALL_ID, speakers: [{ accountId: PEER_ACCOUNT_ID }] };
    vi.mocked(invoke).mockResolvedValue(speakers);
    await expect(dmCallSpeakers()).resolves.toEqual(speakers);
    expect(invoke).toHaveBeenLastCalledWith("dm_call_speakers");
  });

  it("names the one-call rule's refusal", () => {
    expect(DM_CALL_ERROR_CODES).toContain("already_in_call");
  });
});

describe("dmCallLog", () => {
  it("returns a friend's calls", async () => {
    const log = { entries: [logEntry, { ...logEntry, outcome: "missed", connectedAtMs: null }] };
    vi.mocked(invoke).mockResolvedValue(log);
    await expect(dmCallLog(PEER_ACCOUNT_ID)).resolves.toEqual(log);
    expect(invoke).toHaveBeenCalledWith("dm_call_log", { peerAccountId: PEER_ACCOUNT_ID });
  });

  it.each([
    ["unknown outcome", { entries: [{ ...logEntry, outcome: "exploded" }] }],
    ["extra entry key", { entries: [{ ...logEntry, extra: 1 }] }],
    ["fractional duration", { entries: [{ ...logEntry, durationMs: 1.5 }] }],
    ["entries not a list", { entries: {} }],
  ])("rejects: %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(dmCallLog(PEER_ACCOUNT_ID)).rejects.toThrow();
  });
});

describe("events", () => {
  it("accepts explicit local reasons in the transient envelope and refuses bare or forged payloads", async () => {
    vi.mocked(listen).mockResolvedValue(vi.fn()); const received = vi.fn();
    await listenForDmCallEnded(received);
    const handler = registeredHandler(DM_CALL_ENDED_EVENT);
    handler({ payload: { owner, entry: logEntry, reason: "blocked_locally" } });
    handler({ payload: logEntry });
    handler({ payload: { owner, entry: logEntry, reason: "blocked_by_remote" } });
    handler({ payload: { owner: { ...owner, callSession: "0" }, entry: logEntry, reason: null } });
    handler({ payload: { owner, entry: { ...logEntry, reason: "blocked_locally" }, reason: null } });
    expect(received.mock.calls).toEqual([[{ owner, entry: logEntry, reason: "blocked_locally" }]]);
  });
  /** The handler the bridge registered for `name`, as `listen` received it. */
  function registeredHandler(name: string): (event: { payload: unknown }) => void {
    const call = vi.mocked(listen).mock.calls.find(([event]) => event === name);
    if (call === undefined) throw new Error(`no listener for ${name}`);
    return call[1] as unknown as (event: { payload: unknown }) => void;
  }

  it("hands on a well-formed ring and drops a malformed one", async () => {
    const unlisten = vi.fn();
    vi.mocked(listen).mockResolvedValue(unlisten);
    const onIncoming = vi.fn();
    await expect(listenForDmCallIncoming(onIncoming)).resolves.toBe(unlisten);

    const handler = registeredHandler(DM_CALL_INCOMING_EVENT);
    const ring = { owner, callId: CALL_ID, peerAccountId: PEER_ACCOUNT_ID, video: false,
      ringingSinceMs: 1_000 };
    handler({ payload: ring });
    handler({ payload: { ...ring, callId: "x" } });
    expect(onIncoming.mock.calls).toEqual([[ring]]);
  });

  it("hands on the state at every well-formed change", async () => {
    vi.mocked(listen).mockResolvedValue(vi.fn());
    const onChanged = vi.fn();
    await listenForDmCallChanges(onChanged);

    const handler = registeredHandler(DM_CALL_CHANGED_EVENT);
    handler({ payload: inCallState });
    handler({ payload: { ...inCallState, call: { ...inCallState.call, phase: "on_hold" } } });
    handler({ payload: idleState });
    expect(onChanged.mock.calls).toEqual([[inCallState], [idleState]]);
  });

  it("hands on every well-formed ended call's log entry", async () => {
    vi.mocked(listen).mockResolvedValue(vi.fn());
    const onEnded = vi.fn();
    await listenForDmCallEnded(onEnded);

    const handler = registeredHandler(DM_CALL_ENDED_EVENT);
    const envelope = { owner, entry: logEntry, reason: null };
    handler({ payload: envelope });
    handler({ payload: null });
    expect(onEnded.mock.calls).toEqual([[envelope]]);
  });

  it("hands on who speaks in the call and drops a malformed set", async () => {
    vi.mocked(listen).mockResolvedValue(vi.fn());
    const onSpeaking = vi.fn();
    await listenForDmCallSpeaking(onSpeaking);

    const handler = registeredHandler(DM_CALL_SPEAKING_EVENT);
    const both = {
      callId: CALL_ID,
      speakers: [{ accountId: owner.accountId }, { accountId: PEER_ACCOUNT_ID }],
    };
    handler({ payload: both });
    handler({ payload: { callId: null, speakers: [{ accountId: PEER_ACCOUNT_ID }] } });
    handler({ payload: { callId: CALL_ID, speakers: [{ accountId: "x" }] } });
    handler({ payload: { callId: CALL_ID, speakers: [], spaceId: null } });
    handler({ payload: { callId: null, speakers: [] } });
    expect(onSpeaking.mock.calls).toEqual([[both], [{ callId: null, speakers: [] }]]);
  });
});
