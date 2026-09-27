import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  listenForScopedVoiceChanges,
  listenForScopedVoiceSpeaking,
  scopedVoiceDevices,
  scopedVoiceJoin,
  scopedVoiceLeave,
  scopedVoiceParticipants,
  scopedVoiceSelectDevices,
  scopedVoiceSetFlags,
  scopedVoiceSetPushToTalk,
  scopedVoiceSetTransmit,
  scopedVoiceSpeakers,
  scopedVoiceState,
  SCOPED_VOICE_CHANGED_EVENT,
  SCOPED_VOICE_SPEAKING_EVENT,
} from "./scopedVoiceBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
}));

const SPACE_ID = "1".repeat(64);
const CHANNEL_ID = "2".repeat(64);
const ACCOUNT_ID = "3".repeat(64);
const DEVICE_ID = "4".repeat(64);
const PEER_ACCOUNT_ID = "5".repeat(64);
const PEER_DEVICE_ID = "6".repeat(64);

const joinedState = {
  channel: { spaceId: SPACE_ID, channelId: CHANNEL_ID, muted: false, deafened: false },
  mediaActive: true,
  mediaError: null,
  pushToTalk: false,
  transmitHeld: false,
  inputDeviceId: null,
  outputDeviceId: "speakers",
};

const idleState = {
  channel: null,
  mediaActive: false,
  mediaError: null,
  pushToTalk: true,
  transmitHeld: false,
  inputDeviceId: null,
  outputDeviceId: null,
};

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(listen).mockReset();
});

describe("scopedVoiceDevices", () => {
  const devices = {
    inputs: [{ deviceId: "mic", name: "Microphone", isDefault: true }],
    outputs: [{ deviceId: "speakers", name: "", isDefault: false }],
    selectedInputDeviceId: null,
    selectedOutputDeviceId: "speakers",
  };

  it("calls the command with no arguments and returns the parsed devices", async () => {
    vi.mocked(invoke).mockResolvedValue(devices);
    await expect(scopedVoiceDevices()).resolves.toEqual(devices);
    expect(invoke).toHaveBeenCalledWith("scoped_voice_devices");
  });

  it.each([
    ["extra top-level key", { ...devices, extra: true }],
    ["extra device key", { ...devices, inputs: [{ ...devices.inputs[0], extra: 1 }] }],
    ["empty device id", { ...devices, inputs: [{ ...devices.inputs[0], deviceId: "" }] }],
    ["non-boolean isDefault", { ...devices, outputs: [{ ...devices.outputs[0], isDefault: "no" }] }],
    ["empty selected id", { ...devices, selectedInputDeviceId: "" }],
  ])("rejects: %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedVoiceDevices()).rejects.toThrow();
  });
});

describe("scopedVoiceSelectDevices", () => {
  it("passes both ids, null for the system default, and returns the state", async () => {
    vi.mocked(invoke).mockResolvedValue(joinedState);
    await expect(scopedVoiceSelectDevices(null, "speakers")).resolves.toEqual(joinedState);
    expect(invoke).toHaveBeenCalledWith("scoped_voice_select_devices", {
      inputDeviceId: null,
      outputDeviceId: "speakers",
    });
  });

  it("refuses an empty or oversized device id before invoking", async () => {
    await expect(scopedVoiceSelectDevices("", null)).rejects.toThrow("inputDeviceId is invalid");
    await expect(scopedVoiceSelectDevices(null, "x".repeat(1_025))).rejects.toThrow(
      "outputDeviceId is invalid",
    );
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("scopedVoiceJoin", () => {
  it("pre-validates both ids before invoking", async () => {
    await expect(scopedVoiceJoin("bad", CHANNEL_ID)).rejects.toThrow("spaceId is invalid");
    await expect(scopedVoiceJoin(SPACE_ID, "bad")).rejects.toThrow("channelId is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("returns the state it joined into", async () => {
    vi.mocked(invoke).mockResolvedValue(joinedState);
    await expect(scopedVoiceJoin(SPACE_ID, CHANNEL_ID)).resolves.toEqual(joinedState);
    expect(invoke).toHaveBeenCalledWith("scoped_voice_join", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
    });
  });

  it("returns a join without media and its reason", async () => {
    const withoutMedia = { ...joinedState, mediaActive: false, mediaError: "device_unavailable" };
    vi.mocked(invoke).mockResolvedValue(withoutMedia);
    await expect(scopedVoiceJoin(SPACE_ID, CHANNEL_ID)).resolves.toEqual(withoutMedia);
  });

  it.each([
    ["unknown media error", { ...joinedState, mediaError: "on_fire" }],
    ["extra state key", { ...joinedState, extra: true }],
    ["extra channel key", { ...joinedState, channel: { ...joinedState.channel, extra: 1 } }],
    ["bad channel id", { ...joinedState, channel: { ...joinedState.channel, channelId: "short" } }],
    ["non-boolean muted", { ...joinedState, channel: { ...joinedState.channel, muted: 0 } }],
    ["non-boolean transmitHeld", { ...joinedState, transmitHeld: null }],
  ])("rejects: %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedVoiceJoin(SPACE_ID, CHANNEL_ID)).rejects.toThrow();
  });
});

describe("state commands", () => {
  it("leaves, reads the state, and sets flags and push-to-talk", async () => {
    vi.mocked(invoke).mockResolvedValue(idleState);
    await expect(scopedVoiceLeave()).resolves.toEqual(idleState);
    expect(invoke).toHaveBeenLastCalledWith("scoped_voice_leave");
    await expect(scopedVoiceState()).resolves.toEqual(idleState);
    expect(invoke).toHaveBeenLastCalledWith("scoped_voice_state");

    vi.mocked(invoke).mockResolvedValue(joinedState);
    await scopedVoiceSetFlags(true, false);
    expect(invoke).toHaveBeenLastCalledWith("scoped_voice_set_flags", {
      muted: true,
      deafened: false,
    });
    await scopedVoiceSetPushToTalk(true);
    expect(invoke).toHaveBeenLastCalledWith("scoped_voice_set_push_to_talk", { enabled: true });
  });

  it("holds the push-to-talk gate and reads whether capture is sent", async () => {
    vi.mocked(invoke).mockResolvedValue({ transmitting: true });
    await expect(scopedVoiceSetTransmit(true)).resolves.toEqual({ transmitting: true });
    expect(invoke).toHaveBeenCalledWith("scoped_voice_set_transmit", { held: true });

    vi.mocked(invoke).mockResolvedValue({ transmitting: "yes" });
    await expect(scopedVoiceSetTransmit(false)).rejects.toThrow();
  });
});

describe("scopedVoiceParticipants", () => {
  const local = {
    accountId: ACCOUNT_ID,
    displayName: null,
    deviceId: DEVICE_ID,
    muted: false,
    deafened: false,
    sinceMs: 1_700_000_000_000,
    isLocal: true,
    link: null,
    blocked: false,
  };
  const peer = {
    accountId: PEER_ACCOUNT_ID,
    displayName: null,
    deviceId: PEER_DEVICE_ID,
    muted: true,
    deafened: false,
    sinceMs: 1_700_000_000_500,
    isLocal: false,
    link: { state: "connected", path: "direct", initiator: true },
    blocked: false,
  };

  it("pre-validates ids and returns participants with their links", async () => {
    await expect(scopedVoiceParticipants("bad", CHANNEL_ID)).rejects.toThrow("spaceId is invalid");
    expect(invoke).not.toHaveBeenCalled();

    vi.mocked(invoke).mockResolvedValue({ participants: [local, peer] });
    await expect(scopedVoiceParticipants(SPACE_ID, CHANNEL_ID)).resolves.toEqual({
      participants: [local, peer],
    });
    expect(invoke).toHaveBeenCalledWith("scoped_voice_participants", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
    });
  });

  it("returns a participant's display name", async () => {
    const named = { ...peer, displayName: "Ada" };
    vi.mocked(invoke).mockResolvedValue({ participants: [named] });
    await expect(scopedVoiceParticipants(SPACE_ID, CHANNEL_ID)).resolves.toEqual({
      participants: [named],
    });
  });

  it("returns a participant the local account blocked, flagged (plan slice S40)", async () => {
    const blocked = { ...peer, blocked: true };
    vi.mocked(invoke).mockResolvedValue({ participants: [blocked] });
    await expect(scopedVoiceParticipants(SPACE_ID, CHANNEL_ID)).resolves.toEqual({
      participants: [blocked],
    });
  });

  it.each([
    [{ state: "dialing" }],
    [{ state: "awaiting_peer" }],
    [{ state: "connected", path: "relayed", initiator: false }],
    [{ state: "retrying", reason: "failed" }],
    [{ state: "retrying", reason: "busy" }],
  ])("accepts the link %j", async (link) => {
    vi.mocked(invoke).mockResolvedValue({ participants: [{ ...peer, link }] });
    await expect(scopedVoiceParticipants(SPACE_ID, CHANNEL_ID)).resolves.toEqual({
      participants: [{ ...peer, link }],
    });
  });

  it.each([
    ["unknown link state", { ...peer, link: { state: "linked" } }],
    ["unknown path", { ...peer, link: { state: "connected", path: "carrier", initiator: true } }],
    ["unknown retry reason", { ...peer, link: { state: "retrying", reason: "tired" } }],
    ["extra link key", { ...peer, link: { state: "dialing", since: 1 } }],
    ["negative sinceMs", { ...peer, sinceMs: -1 }],
    ["extra participant key", { ...peer, extra: true }],
    ["non-string displayName", { ...peer, displayName: false }],
    ["non-boolean blocked", { ...peer, blocked: "yes" }],
    ["missing blocked", (({ blocked: _blocked, ...rest }) => rest)(peer)],
  ])("rejects: %s", async (_label, participant) => {
    vi.mocked(invoke).mockResolvedValue({ participants: [participant] });
    await expect(scopedVoiceParticipants(SPACE_ID, CHANNEL_ID)).rejects.toThrow();
  });
});

describe("scopedVoiceSpeakers", () => {
  const speaking = {
    spaceId: SPACE_ID,
    channelId: CHANNEL_ID,
    speakers: [{ accountId: PEER_ACCOUNT_ID, deviceId: PEER_DEVICE_ID }],
  };

  it("returns who speaks, and nobody outside a channel", async () => {
    vi.mocked(invoke).mockResolvedValue(speaking);
    await expect(scopedVoiceSpeakers()).resolves.toEqual(speaking);
    expect(invoke).toHaveBeenCalledWith("scoped_voice_speakers");

    const outside = { spaceId: null, channelId: null, speakers: [] };
    vi.mocked(invoke).mockResolvedValue(outside);
    await expect(scopedVoiceSpeakers()).resolves.toEqual(outside);
  });

  it.each([
    ["speakers outside a channel", { ...speaking, spaceId: null, channelId: null }],
    ["a channel without its Space", { ...speaking, spaceId: null }],
    ["bad speaker id", { ...speaking, speakers: [{ accountId: "short", deviceId: DEVICE_ID }] }],
  ])("rejects: %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedVoiceSpeakers()).rejects.toThrow();
  });
});

describe("voice events", () => {
  /** The handler the bridge registered for `name`, as `listen` received it. */
  function registeredHandler(name: string): (event: { payload: unknown }) => void {
    const call = vi.mocked(listen).mock.calls.find(([event]) => event === name);
    if (call === undefined) throw new Error(`no listener for ${name}`);
    return call[1] as unknown as (event: { payload: unknown }) => void;
  }

  it("hands on well-formed voice changes and drops malformed ones", async () => {
    const unlisten = vi.fn();
    vi.mocked(listen).mockResolvedValue(unlisten);
    const onChanged = vi.fn();
    await expect(listenForScopedVoiceChanges(onChanged)).resolves.toBe(unlisten);

    const handler = registeredHandler(SCOPED_VOICE_CHANGED_EVENT);
    handler({ payload: { kind: "state" } });
    handler({ payload: { kind: "links" } });
    handler({ payload: { kind: "speakers" } });
    handler({ payload: { kind: "state", extra: true } });
    expect(onChanged.mock.calls).toEqual([[{ kind: "state" }], [{ kind: "links" }]]);
  });

  it("hands on well-formed speaking sets and drops malformed ones", async () => {
    vi.mocked(listen).mockResolvedValue(vi.fn());
    const onSpeaking = vi.fn();
    await listenForScopedVoiceSpeaking(onSpeaking);

    const handler = registeredHandler(SCOPED_VOICE_SPEAKING_EVENT);
    const speaking = {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      speakers: [{ accountId: ACCOUNT_ID, deviceId: DEVICE_ID }],
    };
    handler({ payload: speaking });
    handler({ payload: { ...speaking, speakers: [{ accountId: ACCOUNT_ID }] } });
    expect(onSpeaking.mock.calls).toEqual([[speaking]]);
  });
});
