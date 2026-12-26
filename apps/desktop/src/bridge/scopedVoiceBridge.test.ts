import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  listenForScopedVoiceChanges,
  listenForScopedVoiceLevel,
  listenForScopedVoiceMicTest,
  listenForScopedVoiceSpeaking,
  scopedVoiceDevices,
  scopedVoiceJoin,
  scopedVoiceLeave,
  scopedVoiceMicTest,
  scopedVoiceParticipants,
  scopedVoicePeerVolumes,
  scopedVoiceSelectDevices,
  scopedVoiceSetFlags,
  scopedVoiceSetInputSensitivity,
  scopedVoiceSetNoiseSuppression,
  scopedVoiceSetSystemEcho,
  scopedVoiceSetPeerVolume,
  scopedVoiceSetPushToTalk,
  scopedVoiceSetTransmit,
  scopedVoiceSpeakers,
  scopedVoiceState,
  SCOPED_VOICE_CHANGED_EVENT,
  SCOPED_VOICE_LEVEL_EVENT,
  SCOPED_VOICE_MIC_TEST_EVENT,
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
  channel: { joinId: "1".repeat(32), video: false, canShare: true,
    spaceId: SPACE_ID, channelId: CHANNEL_ID, muted: false, deafened: false },
  mediaActive: true,
  mediaError: null,
  deviceState: "ready",
  pushToTalk: false,
  transmitHeld: false,
  inputDeviceId: null,
  outputDeviceId: "speakers",
  aiNoiseSuppression: true,
  inputSensitivity: 0,
  systemEcho: null,
  call: { forwarded: false, relayingFor: 0, notice: null },
};

const idleState = {
  channel: null,
  mediaActive: false,
  mediaError: null,
  deviceState: null,
  pushToTalk: true,
  transmitHeld: false,
  inputDeviceId: null,
  outputDeviceId: null,
  aiNoiseSuppression: false,
  inputSensitivity: 35,
  systemEcho: null,
  call: { forwarded: false, relayingFor: 0, notice: null },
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
    const withoutMedia = {
      ...joinedState,
      mediaActive: false,
      mediaError: "device_unavailable",
      deviceState: null,
    };
    vi.mocked(invoke).mockResolvedValue(withoutMedia);
    await expect(scopedVoiceJoin(SPACE_ID, CHANNEL_ID)).resolves.toEqual(withoutMedia);
  });

  it("returns media whose devices are lost or replaced by the default", async () => {
    for (const deviceState of ["lost", "fallback"]) {
      const kept = { ...joinedState, deviceState };
      vi.mocked(invoke).mockResolvedValue(kept);
      await expect(scopedVoiceJoin(SPACE_ID, CHANNEL_ID)).resolves.toEqual(kept);
    }
  });

  it.each([
    ["unknown media error", { ...joinedState, mediaError: "on_fire" }],
    ["unknown device state", { ...joinedState, deviceState: "gone" }],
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
    video: false,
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
    video: false,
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

describe("state fields of the noise suppression and the sensitivity", () => {
  it.each([
    [
      "a missing aiNoiseSuppression",
      (({ aiNoiseSuppression: _dropped, ...rest }) => rest)(joinedState),
    ],
    [
      "a missing inputSensitivity",
      (({ inputSensitivity: _dropped, ...rest }) => rest)(joinedState),
    ],
    ["a non-boolean aiNoiseSuppression", { ...joinedState, aiNoiseSuppression: "on" }],
    ["a missing systemEcho", (({ systemEcho: _dropped, ...rest }) => rest)(joinedState)],
    ["a non-boolean systemEcho", { ...joinedState, systemEcho: "on" }],
    ["a sensitivity beyond 100", { ...joinedState, inputSensitivity: 101 }],
    ["a fractional sensitivity", { ...joinedState, inputSensitivity: 12.5 }],
    ["a negative sensitivity", { ...joinedState, inputSensitivity: -1 }],
  ])("rejects a state with %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedVoiceState()).rejects.toThrow();
  });
});

describe("scopedVoiceSetNoiseSuppression", () => {
  it("turns it on or off and returns the state", async () => {
    vi.mocked(invoke).mockResolvedValue(idleState);
    await expect(scopedVoiceSetNoiseSuppression(false)).resolves.toEqual(idleState);
    expect(invoke).toHaveBeenCalledWith("scoped_voice_set_noise_suppression", { enabled: false });
    await scopedVoiceSetNoiseSuppression(true);
    expect(invoke).toHaveBeenLastCalledWith("scoped_voice_set_noise_suppression", {
      enabled: true,
    });
  });

  it("refuses a value that is not a boolean before invoking", async () => {
    await expect(scopedVoiceSetNoiseSuppression("yes" as unknown as boolean)).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("scopedVoiceSetSystemEcho", () => {
  it("turns it on or off and returns the state", async () => {
    vi.mocked(invoke).mockResolvedValue({ ...idleState, systemEcho: true });
    await expect(scopedVoiceSetSystemEcho(true)).resolves.toEqual({
      ...idleState,
      systemEcho: true,
    });
    expect(invoke).toHaveBeenCalledWith("scoped_voice_set_system_echo", { enabled: true });
  });

  it("refuses a value that is not a boolean before invoking", async () => {
    await expect(scopedVoiceSetSystemEcho("yes" as unknown as boolean)).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("scopedVoiceSetInputSensitivity", () => {
  it("sends the percent with whether it is kept, and returns the state", async () => {
    vi.mocked(invoke).mockResolvedValue(idleState);
    await expect(scopedVoiceSetInputSensitivity(35, false)).resolves.toEqual(idleState);
    expect(invoke).toHaveBeenCalledWith("scoped_voice_set_input_sensitivity", {
      percent: 35,
      commit: false,
    });
    await scopedVoiceSetInputSensitivity(100, true);
    expect(invoke).toHaveBeenLastCalledWith("scoped_voice_set_input_sensitivity", {
      percent: 100,
      commit: true,
    });
  });

  it.each([-1, 101, 12.5, Number.NaN])("refuses %s before invoking", async (percent) => {
    await expect(scopedVoiceSetInputSensitivity(percent, true)).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("scopedVoiceMicTest", () => {
  const off = { active: false, hearing: false, source: null, error: null };
  const device = { active: true, hearing: false, source: "device", error: null };

  it("asks for the test and for hearing, and returns how it stands", async () => {
    vi.mocked(invoke).mockResolvedValue({ ...device, hearing: true });
    await expect(scopedVoiceMicTest(true, true)).resolves.toEqual({ ...device, hearing: true });
    expect(invoke).toHaveBeenCalledWith("scoped_voice_mic_test", { active: true, hearing: true });
    vi.mocked(invoke).mockResolvedValue(off);
    await expect(scopedVoiceMicTest(false, false)).resolves.toEqual(off);
    expect(invoke).toHaveBeenLastCalledWith("scoped_voice_mic_test", {
      active: false,
      hearing: false,
    });
  });

  it.each([
    ["the test's own devices", device],
    ["a call's level", { active: true, hearing: false, source: "call", error: null }],
    ["devices that do not open", { ...device, error: "device_busy" }],
    ["a refused microphone", { ...device, error: "permission_denied" }],
  ])("accepts %s", async (_label, status) => {
    vi.mocked(invoke).mockResolvedValue(status);
    await expect(scopedVoiceMicTest(true, false)).resolves.toEqual(status);
  });

  it.each([
    ["an extra key", { ...device, extra: 1 }],
    ["an unknown source", { ...device, source: "cloud" }],
    ["an unknown error", { ...device, error: "on_fire" }],
    ["a session error, which the test's devices never meet", { ...device, error: "session_busy" }],
    ["a test that runs without a source", { ...device, source: null }],
    ["a source without a test", { ...off, source: "device" }],
    [
      "hearing outside the test's own devices",
      { active: true, hearing: true, source: "call", error: null },
    ],
    ["hearing while the test is off", { ...off, hearing: true }],
    ["a non-boolean active", { ...device, active: 1 }],
  ])("rejects %s", async (_label, status) => {
    vi.mocked(invoke).mockResolvedValue(status);
    await expect(scopedVoiceMicTest(true, false)).rejects.toThrow();
  });
});

describe("per-person volumes", () => {
  const louder = { accountId: PEER_ACCOUNT_ID, gainPercent: 150, muted: false };
  const muted = { accountId: ACCOUNT_ID, gainPercent: 100, muted: true };

  it("lists the volumes that differ from the default", async () => {
    vi.mocked(invoke).mockResolvedValue({ volumes: [louder, muted] });
    await expect(scopedVoicePeerVolumes()).resolves.toEqual([louder, muted]);
    expect(invoke).toHaveBeenCalledWith("scoped_voice_peer_volumes");
  });

  it.each([
    ["an extra key", { volumes: [{ ...louder, extra: 1 }] }],
    ["a gain beyond 200", { volumes: [{ ...louder, gainPercent: 201 }] }],
    ["a fractional gain", { volumes: [{ ...louder, gainPercent: 99.5 }] }],
    ["a malformed account", { volumes: [{ ...louder, accountId: "short" }] }],
    ["a non-boolean muted", { volumes: [{ ...louder, muted: "no" }] }],
    ["an extra top-level key", { volumes: [], extra: true }],
  ])("rejects a list with %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedVoicePeerVolumes()).rejects.toThrow();
  });

  it("sets a person's volume, keeping it or not, and returns what was set", async () => {
    vi.mocked(invoke).mockResolvedValue(louder);
    await expect(scopedVoiceSetPeerVolume(PEER_ACCOUNT_ID, 150, false, false)).resolves.toEqual(
      louder,
    );
    expect(invoke).toHaveBeenCalledWith("scoped_voice_set_peer_volume", {
      accountId: PEER_ACCOUNT_ID,
      gainPercent: 150,
      muted: false,
      commit: false,
    });
    await scopedVoiceSetPeerVolume(PEER_ACCOUNT_ID, 0, true, true);
    expect(invoke).toHaveBeenLastCalledWith("scoped_voice_set_peer_volume", {
      accountId: PEER_ACCOUNT_ID,
      gainPercent: 0,
      muted: true,
      commit: true,
    });
  });

  it("refuses a malformed account or a gain outside 0..=200 before invoking", async () => {
    await expect(scopedVoiceSetPeerVolume("bad", 100, false, true)).rejects.toThrow(
      "accountId is invalid",
    );
    await expect(scopedVoiceSetPeerVolume(PEER_ACCOUNT_ID, 201, false, true)).rejects.toThrow();
    await expect(scopedVoiceSetPeerVolume(PEER_ACCOUNT_ID, -1, false, true)).rejects.toThrow();
    await expect(scopedVoiceSetPeerVolume(PEER_ACCOUNT_ID, 99.5, false, true)).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("rejects an answer that is not a volume in range", async () => {
    vi.mocked(invoke).mockResolvedValue({ ...louder, gainPercent: 250 });
    await expect(scopedVoiceSetPeerVolume(PEER_ACCOUNT_ID, 150, false, true)).rejects.toThrow();
  });
});

describe("microphone test events", () => {
  function registeredHandler(name: string): (event: { payload: unknown }) => void {
    const call = vi.mocked(listen).mock.calls.find(([event]) => event === name);
    if (call === undefined) throw new Error(`no listener for ${name}`);
    return call[1] as unknown as (event: { payload: unknown }) => void;
  }

  it("hands on well-formed input levels and drops malformed ones", async () => {
    const unlisten = vi.fn();
    vi.mocked(listen).mockResolvedValue(unlisten);
    const onLevel = vi.fn();
    await expect(listenForScopedVoiceLevel(onLevel)).resolves.toBe(unlisten);

    const handler = registeredHandler(SCOPED_VOICE_LEVEL_EVENT);
    handler({ payload: { level: 0.25, open: true } });
    handler({ payload: { level: 0, open: false } });
    handler({ payload: { level: 1, open: true } });
    handler({ payload: { level: 1.5, open: true } });
    handler({ payload: { level: -0.1, open: true } });
    handler({ payload: { level: Number.NaN, open: true } });
    handler({ payload: { level: "loud", open: true } });
    handler({ payload: { level: 0.5 } });
    handler({ payload: { level: 0.5, open: true, extra: 1 } });
    expect(onLevel.mock.calls).toEqual([
      [{ level: 0.25, open: true }],
      [{ level: 0, open: false }],
      [{ level: 1, open: true }],
    ]);
  });

  it("hands on well-formed test statuses and drops malformed ones", async () => {
    vi.mocked(listen).mockResolvedValue(vi.fn());
    const onStatus = vi.fn();
    await listenForScopedVoiceMicTest(onStatus);

    const handler = registeredHandler(SCOPED_VOICE_MIC_TEST_EVENT);
    const listening = { active: true, hearing: true, source: "device", error: null };
    handler({ payload: listening });
    handler({ payload: { ...listening, source: null } });
    handler({ payload: { ...listening, source: "call" } });
    handler({ payload: { ...listening, extra: true } });
    expect(onStatus.mock.calls).toEqual([[listening]]);
  });
});

describe("the camera hint", () => {
  ;

  it.each([{ joinId: "1".repeat(31) }, { video: "yes" }, { canShare: 1 }])(
    "refuses a channel with %o", async field => {
      vi.mocked(invoke).mockResolvedValue({ ...joinedState,
        channel: { ...joinedState.channel, ...field } });
      await expect(scopedVoiceState()).rejects.toThrow();
    });
});
