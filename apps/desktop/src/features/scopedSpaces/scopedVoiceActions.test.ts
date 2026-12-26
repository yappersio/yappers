import { beforeEach, describe, expect, it, vi } from "vitest";

import { uiSound } from "../../app/sounds/uiSounds";
import {
  scopedVoiceDevices,
  scopedVoiceJoin,
  scopedVoiceLeave,
  scopedVoiceParticipants,
  scopedVoiceSelectDevices,
  scopedVoiceSetFlags,
  scopedVoiceSetNoiseSuppression,
  scopedVoiceSetSystemEcho,
  scopedVoiceSetPushToTalk,
  scopedVoiceSetTransmit,
  scopedVoiceSpeakers,
  scopedVoiceState,
  type ScopedVoiceState,
} from "../../bridge/scopedVoiceBridge";

import type { ArbiterResult, CallArbiter, CallIntent, VoiceSide } from "../calls/callArbiter";

import { scopedVoiceParticipantsKey } from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import {
  joinScopedVoiceChannel,
  leaveScopedVoiceChannel,
  loadScopedVoiceDevices,
  refreshScopedVoiceSpeakers,
  refreshScopedVoiceState,
  retryScopedVoiceMedia,
  selectScopedVoiceDevices,
  sendScopedVoiceTransmit,
  setScopedVoiceNoiseSuppression,
  setScopedVoiceSystemEcho,
  setScopedVoicePushToTalk,
  setScopedVoiceShortcut,
  toggleScopedVoiceFlag,
  voiceSideOf,
} from "./scopedVoiceActions";
import { DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE } from "./scopedVoiceKeyBinding";
import {
  createScopedVoiceStore,
  nextScopedVoiceGeneration,
  NO_SCOPED_VOICE_SPEAKERS,
  type ScopedVoiceStore,
} from "./scopedVoiceStore";

vi.mock("../../app/sounds/uiSounds", () => ({ uiSound: vi.fn() }));

vi.mock("../../bridge/scopedVoiceBridge", () => ({
  scopedVoiceDevices: vi.fn(),
  scopedVoiceJoin: vi.fn(),
  scopedVoiceLeave: vi.fn(),
  scopedVoiceParticipants: vi.fn(),
  scopedVoiceSelectDevices: vi.fn(),
  scopedVoiceSetFlags: vi.fn(),
  scopedVoiceSetNoiseSuppression: vi.fn(),
  scopedVoiceSetSystemEcho: vi.fn(),
  scopedVoiceSetPushToTalk: vi.fn(),
  scopedVoiceSetTransmit: vi.fn(),
  scopedVoiceSpeakers: vi.fn(),
  scopedVoiceState: vi.fn(),
}));

const ACCOUNT_ID = "acc-1";
const SPACE_ID = "1".repeat(64);
const LOUNGE_ID = "2".repeat(64);
const STAGE_ID = "3".repeat(64);

function voiceState(overrides: Partial<ScopedVoiceState> = {}): ScopedVoiceState {
  return {
    channel: null,
    mediaActive: false,
    mediaError: null,
    deviceState: null,
    pushToTalk: false,
    transmitHeld: false,
    inputDeviceId: null,
    outputDeviceId: null,
    aiNoiseSuppression: true,
    inputSensitivity: 0,
    systemEcho: null,
    call: { forwarded: false, relayingFor: 0, notice: null },
    ...overrides,
  };
}

function inChannel(
  channelId: string,
  flags: { muted: boolean; deafened: boolean } = { muted: false, deafened: false },
  overrides: Partial<ScopedVoiceState> = {},
): ScopedVoiceState {
  return voiceState({
    channel: { joinId: "1".repeat(32), video: false, canShare: true,
      spaceId: SPACE_ID, channelId, ...flags },
    mediaActive: true,
    ...overrides,
  });
}

function stores(voice: ScopedVoiceState | null = null) {
  const store = createScopedVoiceStore();
  store.getState().activateAccount(ACCOUNT_ID, DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE);
  if (voice !== null) store.getState().applyVoice(nextScopedVoiceGeneration(), voice);
  const queryStore = createScopedSpaceQueryStore();
  return { store, queryStore };
}

function cacheParticipants(
  queryStore: ReturnType<typeof createScopedSpaceQueryStore>,
  channelId: string,
) {
  queryStore.getState().replace(scopedVoiceParticipantsKey(SPACE_ID, channelId), {
    kind: "voiceParticipants",
    spaceId: SPACE_ID,
    channelId,
    status: "ready",
    participants: [],
    requestGeneration: 0,
    errorCode: null,
  });
}

beforeEach(() => {
  vi.mocked(scopedVoiceDevices).mockReset();
  vi.mocked(scopedVoiceJoin).mockReset();
  vi.mocked(scopedVoiceLeave).mockReset();
  vi.mocked(scopedVoiceParticipants).mockReset().mockResolvedValue({ participants: [] });
  vi.mocked(scopedVoiceSelectDevices).mockReset();
  vi.mocked(scopedVoiceSetFlags).mockReset();
  vi.mocked(scopedVoiceSetNoiseSuppression).mockReset();
  vi.mocked(scopedVoiceSetPushToTalk).mockReset();
  vi.mocked(scopedVoiceSetTransmit).mockReset().mockResolvedValue({ transmitting: true });
  vi.mocked(scopedVoiceState).mockReset();
});

describe("joinScopedVoiceChannel", () => {
  it("applies a group command's answer through the shared voice lifecycle", async () => {
    const { store, queryStore } = stores(voiceState());
    const joinGroup = vi.fn().mockResolvedValue(inChannel(LOUNGE_ID));
    await joinScopedVoiceChannel(store, queryStore, SPACE_ID, LOUNGE_ID, arbiterAnswering().arbiter, joinGroup);
    expect(joinGroup).toHaveBeenCalledOnce();
    expect(scopedVoiceJoin).not.toHaveBeenCalled();
    expect(store.getState().voice?.channel?.channelId).toBe(LOUNGE_ID);
    expect(store.getState().pending).toBeNull();
  });

  it("joins through the bridge, applies the answered state and refreshes the channel's participants", async () => {
    const { store, queryStore } = stores(voiceState());
    cacheParticipants(queryStore, LOUNGE_ID);
    vi.mocked(scopedVoiceJoin).mockResolvedValue(inChannel(LOUNGE_ID));

    const joining = joinScopedVoiceChannel(store, queryStore, SPACE_ID, LOUNGE_ID);
    expect(store.getState().pending).toBe("join");
    expect(store.getState().joiningChannelId).toBe(LOUNGE_ID);
    await joining;

    expect(scopedVoiceJoin).toHaveBeenCalledWith(SPACE_ID, LOUNGE_ID);
    expect(store.getState().voice?.channel?.channelId).toBe(LOUNGE_ID);
    expect(store.getState().pending).toBeNull();
    expect(store.getState().joiningChannelId).toBeNull();
    expect(scopedVoiceParticipants).toHaveBeenCalledWith(SPACE_ID, LOUNGE_ID);
  });

  it("moves from the channel it is in, refreshing both channels' cached participants", async () => {
    const { store, queryStore } = stores(inChannel(LOUNGE_ID));
    cacheParticipants(queryStore, LOUNGE_ID);
    cacheParticipants(queryStore, STAGE_ID);
    vi.mocked(scopedVoiceJoin).mockResolvedValue(inChannel(STAGE_ID));

    await joinScopedVoiceChannel(store, queryStore, SPACE_ID, STAGE_ID);

    expect(scopedVoiceJoin).toHaveBeenCalledWith(SPACE_ID, STAGE_ID);
    expect(scopedVoiceParticipants).toHaveBeenCalledWith(SPACE_ID, STAGE_ID);
    expect(scopedVoiceParticipants).toHaveBeenCalledWith(SPACE_ID, LOUNGE_ID);
  });

  it("does nothing for the channel it is already in", async () => {
    const { store, queryStore } = stores(inChannel(LOUNGE_ID));
    await joinScopedVoiceChannel(store, queryStore, SPACE_ID, LOUNGE_ID);
    expect(scopedVoiceJoin).not.toHaveBeenCalled();
  });

  it("keeps a refusal's code for the panel and clears it with the next command", async () => {
    const { store, queryStore } = stores(voiceState());
    vi.mocked(scopedVoiceJoin).mockRejectedValue({ code: "scoped_rejected", message: "no" });
    await joinScopedVoiceChannel(store, queryStore, SPACE_ID, LOUNGE_ID);
    expect(store.getState().errorCode).toBe("scoped_rejected");
    expect(store.getState().voice?.channel).toBeNull();

    vi.mocked(scopedVoiceJoin).mockResolvedValue(inChannel(LOUNGE_ID));
    await joinScopedVoiceChannel(store, queryStore, SPACE_ID, LOUNGE_ID);
    expect(store.getState().errorCode).toBeNull();
  });

  it("runs one command at a time", async () => {
    const { store, queryStore } = stores(voiceState());
    let finish: (state: ScopedVoiceState) => void = () => {};
    vi.mocked(scopedVoiceJoin).mockReturnValue(
      new Promise((resolve) => {
        finish = resolve;
      }),
    );
    const first = joinScopedVoiceChannel(store, queryStore, SPACE_ID, LOUNGE_ID);
    await joinScopedVoiceChannel(store, queryStore, SPACE_ID, STAGE_ID);
    // The first command asks for the microphone first (#187), so its join lands a turn later.
    await vi.waitFor(() => expect(scopedVoiceJoin).toHaveBeenCalledTimes(1));
    finish(inChannel(LOUNGE_ID));
    await first;
  });

  it("never lets a slower answer overwrite a newer state", async () => {
    const { store, queryStore } = stores(voiceState());
    let finish: (state: ScopedVoiceState) => void = () => {};
    vi.mocked(scopedVoiceJoin).mockReturnValue(
      new Promise((resolve) => {
        finish = resolve;
      }),
    );
    const joining = joinScopedVoiceChannel(store, queryStore, SPACE_ID, LOUNGE_ID);
    // A state event read after the join started lands first.
    vi.mocked(scopedVoiceState).mockResolvedValue(inChannel(STAGE_ID));
    await refreshScopedVoiceState(store);
    finish(inChannel(LOUNGE_ID));
    await joining;
    expect(store.getState().voice?.channel?.channelId).toBe(STAGE_ID);
  });

  it("drops an answer that arrives for an account no longer active", async () => {
    const { store, queryStore } = stores(voiceState());
    let finish: (state: ScopedVoiceState) => void = () => {};
    vi.mocked(scopedVoiceJoin).mockReturnValue(
      new Promise((resolve) => {
        finish = resolve;
      }),
    );
    const joining = joinScopedVoiceChannel(store, queryStore, SPACE_ID, LOUNGE_ID);
    store.getState().activateAccount("acc-2", DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE);
    finish(inChannel(LOUNGE_ID));
    await joining;
    expect(store.getState().voice).toBeNull();
  });
});

/** An arbiter that records the intent and answers `result`, or runs the action given none. */
function arbiterAnswering(result?: ArbiterResult<never>) {
  const runs: { intent: CallIntent; seen: ScopedVoiceState | null }[] = [];
  const arbiter: CallArbiter = {
    async run<T>(intent: CallIntent, voice: VoiceSide, act: () => Promise<T>) {
      runs.push({ intent, seen: voice.read() });
      if (result !== undefined) return result as ArbiterResult<T>;
      return { status: "done", value: await act() };
    },
  };
  return { arbiter, runs };
}

describe("joinScopedVoiceChannel and the call arbiter", () => {
  it("joins through the arbiter, which sees the voice session as it is", async () => {
    const { store, queryStore } = stores(inChannel(LOUNGE_ID));
    const { arbiter, runs } = arbiterAnswering();
    vi.mocked(scopedVoiceJoin).mockResolvedValue(inChannel(STAGE_ID));

    await joinScopedVoiceChannel(store, queryStore, SPACE_ID, STAGE_ID, arbiter);

    expect(runs).toHaveLength(1);
    expect(runs[0].intent).toEqual({ kind: "joinVoice", spaceId: SPACE_ID, channelId: STAGE_ID });
    expect(runs[0].seen?.channel?.channelId).toBe(LOUNGE_ID);
    expect(store.getState().voice?.channel?.channelId).toBe(STAGE_ID);
  });

  it("keeps the join pending while the arbiter asks, and disables the controls meanwhile", async () => {
    const { store, queryStore } = stores(voiceState());
    let answer: (result: ArbiterResult<never>) => void = () => {};
    const arbiter: CallArbiter = {
      run: () => new Promise((resolve) => (answer = resolve as typeof answer)) as never,
    };

    const joining = joinScopedVoiceChannel(store, queryStore, SPACE_ID, LOUNGE_ID, arbiter);
    expect(store.getState().pending).toBe("join");
    expect(store.getState().joiningChannelId).toBe(LOUNGE_ID);
    // A second press meanwhile is the double click: one command at a time.
    await joinScopedVoiceChannel(store, queryStore, SPACE_ID, STAGE_ID, arbiter);

    answer({ status: "cancelled" });
    await joining;
    expect(store.getState().pending).toBeNull();
  });

  it.each<[string, ArbiterResult<never>]>([
    ["the person declines the question", { status: "cancelled" }],
    ["the DM call could not be ended", { status: "failed" }],
    ["another arbitration runs", { status: "ignored" }],
    ["the device is there already", { status: "noop" }],
  ])("changes nothing when %s", async (_, result) => {
    const { store, queryStore } = stores(inChannel(LOUNGE_ID));
    cacheParticipants(queryStore, STAGE_ID);
    const { arbiter } = arbiterAnswering(result);

    await joinScopedVoiceChannel(store, queryStore, SPACE_ID, STAGE_ID, arbiter);

    expect(scopedVoiceJoin).not.toHaveBeenCalled();
    expect(scopedVoiceParticipants).not.toHaveBeenCalled();
    expect(store.getState().voice?.channel?.channelId).toBe(LOUNGE_ID);
    expect(store.getState().pending).toBeNull();
    expect(store.getState().errorCode).toBeNull();
  });

  it("keeps a refusal of the join itself for the panel, as before", async () => {
    const { store, queryStore } = stores(voiceState());
    vi.mocked(scopedVoiceJoin).mockRejectedValue({ code: "already_in_call" });

    const { arbiter } = arbiterAnswering();

    await joinScopedVoiceChannel(store, queryStore, SPACE_ID, LOUNGE_ID, arbiter);

    expect(store.getState().errorCode).toBe("already_in_call");
  });
});

describe("voiceSideOf", () => {
  it("reads the session, its command in flight and its changes", () => {
    const { store, queryStore } = stores(inChannel(LOUNGE_ID));
    const side = voiceSideOf(store, queryStore);
    const changes = vi.fn();
    const stop = side.subscribe(changes);

    expect(side.read()?.channel?.channelId).toBe(LOUNGE_ID);
    expect(side.busy()).toBe(false);
    store.getState().begin("flags");
    expect(side.busy()).toBe(true);
    expect(changes).toHaveBeenCalled();

    stop();
    changes.mockClear();
    store.getState().finish(null);
    expect(changes).not.toHaveBeenCalled();
  });

  it("leaves the channel and says whether it is left", async () => {
    const { store, queryStore } = stores(inChannel(LOUNGE_ID));
    vi.mocked(scopedVoiceLeave).mockResolvedValue(voiceState());
    const side = voiceSideOf(store, queryStore);

    expect(await side.leave()).toBe(true);
    expect(store.getState().voice?.channel).toBeNull();
  });

  it("says the channel is not left when the leave was refused", async () => {
    const { store, queryStore } = stores(inChannel(LOUNGE_ID));
    vi.mocked(scopedVoiceLeave).mockRejectedValue({ code: "scoped_internal" });

    expect(await voiceSideOf(store, queryStore).leave()).toBe(false);
    expect(store.getState().voice?.channel?.channelId).toBe(LOUNGE_ID);
  });
});

describe("leaveScopedVoiceChannel", () => {
  it("leaves through the bridge and refreshes the left channel's participants", async () => {
    const { store, queryStore } = stores(inChannel(LOUNGE_ID));
    cacheParticipants(queryStore, LOUNGE_ID);
    vi.mocked(scopedVoiceLeave).mockResolvedValue(voiceState());
    await leaveScopedVoiceChannel(store, queryStore);
    expect(scopedVoiceLeave).toHaveBeenCalledTimes(1);
    expect(store.getState().voice?.channel).toBeNull();
    expect(scopedVoiceParticipants).toHaveBeenCalledWith(SPACE_ID, LOUNGE_ID);
  });
});

describe("toggleScopedVoiceFlag", () => {
  it("mutes and unmutes through the bridge", async () => {
    const { store, queryStore } = stores(inChannel(LOUNGE_ID));
    vi.mocked(scopedVoiceSetFlags).mockResolvedValue(
      inChannel(LOUNGE_ID, { muted: true, deafened: false }),
    );
    await toggleScopedVoiceFlag(store, queryStore, "mute");
    expect(scopedVoiceSetFlags).toHaveBeenLastCalledWith(true, false);
    expect(store.getState().voice?.channel?.muted).toBe(true);

    vi.mocked(scopedVoiceSetFlags).mockResolvedValue(inChannel(LOUNGE_ID));
    await toggleScopedVoiceFlag(store, queryStore, "mute");
    expect(scopedVoiceSetFlags).toHaveBeenLastCalledWith(false, false);
  });

  it("deafening mutes, and undeafening restores the mute from before", async () => {
    const { store, queryStore } = stores(inChannel(LOUNGE_ID, { muted: true, deafened: false }));
    vi.mocked(scopedVoiceSetFlags).mockResolvedValue(
      inChannel(LOUNGE_ID, { muted: true, deafened: true }),
    );
    await toggleScopedVoiceFlag(store, queryStore, "deafen");
    expect(scopedVoiceSetFlags).toHaveBeenLastCalledWith(true, true);

    vi.mocked(scopedVoiceSetFlags).mockResolvedValue(
      inChannel(LOUNGE_ID, { muted: true, deafened: false }),
    );
    await toggleScopedVoiceFlag(store, queryStore, "deafen");
    expect(scopedVoiceSetFlags).toHaveBeenLastCalledWith(true, false);
  });

  it("does nothing outside a voice channel", async () => {
    const { store, queryStore } = stores(voiceState());
    await toggleScopedVoiceFlag(store, queryStore, "mute");
    expect(scopedVoiceSetFlags).not.toHaveBeenCalled();
  });
});

describe("devices", () => {
  const devices = {
    inputs: [{ deviceId: "mic", name: "Microphone", isDefault: true }],
    outputs: [{ deviceId: "speakers", name: "Speakers", isDefault: true }],
    selectedInputDeviceId: null,
    selectedOutputDeviceId: null,
  };

  it("loads the devices, or keeps the audio refusal's code", async () => {
    const { store } = stores();
    vi.mocked(scopedVoiceDevices).mockResolvedValue(devices);
    await loadScopedVoiceDevices(store);
    expect(store.getState().devices).toEqual(devices);
    expect(store.getState().devicesStatus).toBe("ready");

    vi.mocked(scopedVoiceDevices).mockRejectedValue({
      code: "scoped_audio_unavailable",
      message: "",
    });
    await loadScopedVoiceDevices(store);
    expect(store.getState().devicesStatus).toBe("error");
    expect(store.getState().devicesErrorCode).toBe("scoped_audio_unavailable");
    expect(store.getState().devices).toEqual(devices);
  });

  it("selects devices through the bridge and records the selection", async () => {
    const { store } = stores(inChannel(LOUNGE_ID));
    vi.mocked(scopedVoiceDevices).mockResolvedValue(devices);
    await loadScopedVoiceDevices(store);
    vi.mocked(scopedVoiceSelectDevices).mockResolvedValue(
      inChannel(LOUNGE_ID, undefined, { inputDeviceId: "mic" }),
    );
    await selectScopedVoiceDevices(store, "mic", null);
    expect(scopedVoiceSelectDevices).toHaveBeenCalledWith("mic", null);
    expect(store.getState().devices?.selectedInputDeviceId).toBe("mic");
    expect(store.getState().voice?.inputDeviceId).toBe("mic");
  });

  it("shares an activation's pending device read across simultaneous callers", async () => {
    const { store } = stores();
    const answer = deferred<typeof devices>();
    vi.mocked(scopedVoiceDevices).mockReturnValue(answer.promise);
    const first = loadScopedVoiceDevices(store);
    const second = loadScopedVoiceDevices(store);
    const calls = vi.mocked(scopedVoiceDevices).mock.calls.length;
    answer.resolve(devices);
    await Promise.all([first, second]);
    expect(calls).toBe(1);
    expect(store.getState().devicesStatus).toBe("ready");
    expect(store.getState().devices).toEqual(devices);
  });

  it("a new activation can read while the old activation is pending", async () => {
    const { store } = stores();
    const old = deferred<typeof devices>();
    const fresh = deferred<typeof devices>();
    vi.mocked(scopedVoiceDevices).mockReturnValueOnce(old.promise).mockReturnValueOnce(fresh.promise);
    const first = loadScopedVoiceDevices(store);
    store.getState().activateAccount("acc-2", DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE);
    const second = loadScopedVoiceDevices(store);
    fresh.resolve(devices);
    await second;
    old.reject({ code: "scoped_audio_unavailable" });
    await first;
    expect(scopedVoiceDevices).toHaveBeenCalledTimes(2);
    expect(store.getState().accountId).toBe("acc-2");
    expect(store.getState().devicesStatus).toBe("ready");
    expect(store.getState().devicesErrorCode).toBeNull();
  });

  it("retries media by selecting the current devices again", async () => {
    const { store } = stores(
      inChannel(LOUNGE_ID, undefined, {
        mediaActive: false,
        mediaError: "device_unavailable",
        outputDeviceId: "speakers",
      }),
    );
    vi.mocked(scopedVoiceSelectDevices).mockResolvedValue(
      inChannel(LOUNGE_ID, undefined, { outputDeviceId: "speakers" }),
    );
    await retryScopedVoiceMedia(store);
    expect(scopedVoiceSelectDevices).toHaveBeenCalledWith(null, "speakers");
    expect(store.getState().voice?.mediaError).toBeNull();
  });
});

describe("other apps' sound", () => {
  it("is turned on through the bridge, marked while it runs, and kept off when refused", async () => {
    const { store } = stores(voiceState({ systemEcho: false }));
    vi.mocked(scopedVoiceSetSystemEcho).mockReset().mockResolvedValue(
      voiceState({ systemEcho: true }),
    );
    const running = setScopedVoiceSystemEcho(store, true);
    expect(store.getState().pending).toBe("systemEcho");
    await running;
    expect(scopedVoiceSetSystemEcho).toHaveBeenCalledWith(true);
    expect(store.getState().voice?.systemEcho).toBe(true);
    expect(store.getState().pending).toBeNull();

    vi.mocked(scopedVoiceSetSystemEcho).mockRejectedValue({ code: "scoped_storage_unavailable" });
    await setScopedVoiceSystemEcho(store, false);
    expect(store.getState().voice?.systemEcho).toBe(true);
    expect(store.getState().errorCode).toBe("scoped_storage_unavailable");
  });
});

describe("AI noise suppression", () => {
  it("turns it off through the bridge and shows the state the backend answers", async () => {
    const { store } = stores(voiceState());
    vi.mocked(scopedVoiceSetNoiseSuppression).mockResolvedValue(
      voiceState({ aiNoiseSuppression: false }),
    );
    await setScopedVoiceNoiseSuppression(store, false);
    expect(scopedVoiceSetNoiseSuppression).toHaveBeenCalledWith(false);
    expect(store.getState().voice?.aiNoiseSuppression).toBe(false);
    expect(store.getState().pending).toBeNull();
    expect(store.getState().errorCode).toBeNull();
  });

  it("marks the command in flight, so the voice controls wait for it", async () => {
    const { store } = stores(voiceState());
    let settle: (voice: ScopedVoiceState) => void = () => {};
    vi.mocked(scopedVoiceSetNoiseSuppression).mockReturnValue(
      new Promise((resolve) => {
        settle = resolve;
      }),
    );
    const running = setScopedVoiceNoiseSuppression(store, false);
    expect(store.getState().pending).toBe("noiseSuppression");
    settle(voiceState({ aiNoiseSuppression: false }));
    await running;
    expect(store.getState().pending).toBeNull();
  });

  it("keeps the setting and shows the refusal when the backend could not keep it", async () => {
    const { store } = stores(voiceState());
    vi.mocked(scopedVoiceSetNoiseSuppression).mockRejectedValue({
      code: "scoped_storage_unavailable",
    });
    await setScopedVoiceNoiseSuppression(store, false);
    expect(store.getState().voice?.aiNoiseSuppression).toBe(true);
    expect(store.getState().errorCode).toBe("scoped_storage_unavailable");
    expect(store.getState().pending).toBeNull();
  });

  it("does nothing while another voice command runs", async () => {
    const { store } = stores(voiceState());
    store.getState().begin("flags");
    await setScopedVoiceNoiseSuppression(store, false);
    expect(scopedVoiceSetNoiseSuppression).not.toHaveBeenCalled();
    expect(store.getState().pending).toBe("flags");
  });
});

describe("push to talk", () => {
  it("turns push to talk on through the bridge", async () => {
    const { store } = stores(voiceState());
    vi.mocked(scopedVoiceSetPushToTalk).mockResolvedValue(voiceState({ pushToTalk: true }));
    await setScopedVoicePushToTalk(store, true);
    expect(scopedVoiceSetPushToTalk).toHaveBeenCalledWith(true);
    expect(store.getState().voice?.pushToTalk).toBe(true);
  });

  it("keeps a new key for the session and persists it", () => {
    const { store } = stores();
    const write = vi.fn();
    const shortcut = {
      binding: { code: "F8", ctrl: false, alt: false, shift: false, meta: false },
      global: true,
    };
    setScopedVoiceShortcut(store, shortcut, write);
    expect(store.getState().shortcut).toEqual(shortcut);
    expect(write).toHaveBeenCalledWith(shortcut);
  });

  it("holds and closes the transmit gate through the bridge", () => {
    sendScopedVoiceTransmit(true);
    sendScopedVoiceTransmit(false);
    expect(vi.mocked(scopedVoiceSetTransmit).mock.calls).toEqual([[true], [false]]);
  });
});

describe("the interface sounds of voice", () => {
  const heard = () => vi.mocked(uiSound).mock.calls.map((call) => call[0]);

  beforeEach(() => {
    vi.mocked(uiSound).mockClear();
  });

  it("hears a channel joined, and moving to another as a join", async () => {
    const { store, queryStore } = stores(voiceState());
    vi.mocked(scopedVoiceJoin).mockResolvedValue(inChannel(LOUNGE_ID));
    await joinScopedVoiceChannel(store, queryStore, SPACE_ID, LOUNGE_ID);
    vi.mocked(scopedVoiceJoin).mockResolvedValue(inChannel(STAGE_ID));
    await joinScopedVoiceChannel(store, queryStore, SPACE_ID, STAGE_ID);
    expect(heard()).toEqual(["callJoin", "callJoin"]);
  });

  it("is silent when the join is refused, unneeded or declined at the arbiter's question", async () => {
    const { store, queryStore } = stores(inChannel(LOUNGE_ID));
    vi.mocked(scopedVoiceJoin).mockRejectedValue({ code: "scoped_rejected", message: "no" });
    await joinScopedVoiceChannel(store, queryStore, SPACE_ID, STAGE_ID);
    await joinScopedVoiceChannel(store, queryStore, SPACE_ID, LOUNGE_ID);
    const { arbiter } = arbiterAnswering({ status: "cancelled" });
    await joinScopedVoiceChannel(store, queryStore, SPACE_ID, STAGE_ID, arbiter);
    expect(heard()).toEqual([]);
  });

  it("hears the channel left, and nothing when there was none to leave", async () => {
    const { store, queryStore } = stores(inChannel(LOUNGE_ID));
    vi.mocked(scopedVoiceLeave).mockResolvedValue(voiceState());
    await leaveScopedVoiceChannel(store, queryStore);
    expect(heard()).toEqual(["callLeave"]);
    await leaveScopedVoiceChannel(store, queryStore);
    expect(heard()).toEqual(["callLeave"]);
  });

  it("is silent when leaving is refused", async () => {
    const { store, queryStore } = stores(inChannel(LOUNGE_ID));
    vi.mocked(scopedVoiceLeave).mockRejectedValue({ code: "scoped_rejected", message: "no" });
    await leaveScopedVoiceChannel(store, queryStore);
    expect(heard()).toEqual([]);
  });

  it("hears mute and deafen switched on and off, and push to talk too", async () => {
    const { store, queryStore } = stores(inChannel(LOUNGE_ID));
    vi.mocked(scopedVoiceSetFlags).mockResolvedValue(inChannel(LOUNGE_ID, { muted: true, deafened: false }));
    await toggleScopedVoiceFlag(store, queryStore, "mute");
    vi.mocked(scopedVoiceSetFlags).mockResolvedValue(inChannel(LOUNGE_ID));
    await toggleScopedVoiceFlag(store, queryStore, "mute");
    vi.mocked(scopedVoiceSetFlags).mockResolvedValue(inChannel(LOUNGE_ID, { muted: true, deafened: true }));
    await toggleScopedVoiceFlag(store, queryStore, "deafen");
    vi.mocked(scopedVoiceSetFlags).mockResolvedValue(inChannel(LOUNGE_ID, { muted: true, deafened: false }));
    await toggleScopedVoiceFlag(store, queryStore, "deafen");
    vi.mocked(scopedVoiceSetPushToTalk).mockResolvedValue(inChannel(LOUNGE_ID, undefined, { pushToTalk: true }));
    await setScopedVoicePushToTalk(store, true);
    vi.mocked(scopedVoiceSetPushToTalk).mockResolvedValue(inChannel(LOUNGE_ID));
    await setScopedVoicePushToTalk(store, false);
    expect(heard()).toEqual(["toggleOn", "toggleOff", "toggleOn", "toggleOff", "toggleOn", "toggleOff"]);
  });

  it("is silent for an answer that lands after the account changed, and for a state read", async () => {
    const { store, queryStore } = stores(voiceState());
    let finish: (state: ScopedVoiceState) => void = () => {};
    vi.mocked(scopedVoiceJoin).mockReturnValue(
      new Promise((resolve) => {
        finish = resolve;
      }),
    );
    const joining = joinScopedVoiceChannel(store, queryStore, SPACE_ID, LOUNGE_ID);
    store.getState().activateAccount("acc-2", DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE);
    finish(inChannel(LOUNGE_ID));
    await joining;
    // What another device of the account did, or the backend's own change event, is not heard.
    vi.mocked(scopedVoiceState).mockResolvedValue(inChannel(STAGE_ID));
    await refreshScopedVoiceState(store);
    expect(heard()).toEqual([]);
  });

  it("is silent for a toggle outside a channel, and when the bridge refuses one", async () => {
    const outside = stores(voiceState());
    await toggleScopedVoiceFlag(outside.store, outside.queryStore, "mute");
    const inside = stores(inChannel(LOUNGE_ID));
    vi.mocked(scopedVoiceSetFlags).mockRejectedValue({ code: "scoped_rejected", message: "no" });
    await toggleScopedVoiceFlag(inside.store, inside.queryStore, "mute");
    vi.mocked(scopedVoiceSetPushToTalk).mockRejectedValue({ code: "scoped_rejected", message: "no" });
    await setScopedVoicePushToTalk(inside.store, true);
    expect(heard()).toEqual([]);
  });
});

/** A promise the test settles by hand. */
function deferred<T>() {
  let resolve: (value: T) => void = () => {};
  let reject: (error: unknown) => void = () => {};
  const promise = new Promise<T>((onResolve, onReject) => {
    resolve = onResolve;
    reject = onReject;
  });
  return { promise, resolve, reject };
}

/** Switches the store to another account and back to the first one: A, B, A. */
function switchAwayAndBack(store: ScopedVoiceStore) {
  store.getState().activateAccount("acc-2", DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE);
  store.getState().activateAccount(ACCOUNT_ID, DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE);
}

describe("an answer from an earlier activation of the same account (A, B, A)", () => {
  beforeEach(() => {
    vi.mocked(uiSound).mockClear();
  });

  it("counts every activation, even of the same account again", () => {
    const { store } = stores();
    const first = store.getState().activation;
    switchAwayAndBack(store);
    expect(store.getState().accountId).toBe(ACCOUNT_ID);
    expect(store.getState().activation).toBe(first + 2);
  });

  it("lets an old success neither land its state nor finish the new command", async () => {
    const { store } = stores();
    const old = deferred<ScopedVoiceState>();
    const fresh = deferred<ScopedVoiceState>();
    vi.mocked(scopedVoiceSetNoiseSuppression)
      .mockReturnValueOnce(old.promise)
      .mockReturnValueOnce(fresh.promise);
    const oldCommand = setScopedVoiceNoiseSuppression(store, false);
    switchAwayAndBack(store);
    const freshCommand = setScopedVoiceNoiseSuppression(store, true);

    old.resolve(voiceState({ aiNoiseSuppression: false }));
    await oldCommand;
    expect(store.getState().pending).toBe("noiseSuppression");
    expect(store.getState().voice).toBeNull();
    expect(store.getState().errorCode).toBeNull();

    fresh.resolve(voiceState({ aiNoiseSuppression: true }));
    await freshCommand;
    expect(store.getState().pending).toBeNull();
    expect(store.getState().voice?.aiNoiseSuppression).toBe(true);
  });

  it("lets an old refusal neither clear the new command nor show its code", async () => {
    const { store } = stores(voiceState());
    const old = deferred<ScopedVoiceState>();
    const fresh = deferred<ScopedVoiceState>();
    vi.mocked(scopedVoiceSetPushToTalk)
      .mockReturnValueOnce(old.promise)
      .mockReturnValueOnce(fresh.promise);
    const oldCommand = setScopedVoicePushToTalk(store, true);
    switchAwayAndBack(store);
    const freshCommand = setScopedVoicePushToTalk(store, false);

    old.reject({ code: "scoped_stale_binding", message: "" });
    await oldCommand;
    expect(store.getState().pending).toBe("pushToTalk");
    expect(store.getState().errorCode).toBeNull();

    fresh.reject({ code: "scoped_rejected", message: "" });
    await freshCommand;
    expect(store.getState().pending).toBeNull();
    expect(store.getState().errorCode).toBe("scoped_rejected");
    expect(uiSound).not.toHaveBeenCalled();
  });

  it("calls nothing native for a join whose arbiter answered after the switch", async () => {
    const { store, queryStore } = stores(voiceState());
    const waiting = deferred<void>();
    const seenCurrent: (() => boolean)[] = [];
    const arbiter: CallArbiter = {
      async run<T>(
        _intent: CallIntent,
        _voice: VoiceSide,
        act: () => Promise<T>,
        current?: () => boolean,
      ) {
        if (current !== undefined) seenCurrent.push(current);
        await waiting.promise;
        return { status: "done", value: await act() } as ArbiterResult<T>;
      },
    };
    const joining = joinScopedVoiceChannel(store, queryStore, SPACE_ID, LOUNGE_ID, arbiter);
    expect(seenCurrent).toHaveLength(1);
    expect(seenCurrent[0]()).toBe(true);
    switchAwayAndBack(store);
    expect(seenCurrent[0]()).toBe(false);

    waiting.resolve();
    await joining;
    expect(scopedVoiceJoin).not.toHaveBeenCalled();
    expect(store.getState().pending).toBeNull();
    expect(store.getState().voice).toBeNull();
    expect(uiSound).not.toHaveBeenCalled();
  });

  it("lands no old device list, state read or speaking set", async () => {
    const { store } = stores();
    const devices = deferred<Awaited<ReturnType<typeof scopedVoiceDevices>>>();
    const state = deferred<ScopedVoiceState>();
    const speakers = deferred<Awaited<ReturnType<typeof scopedVoiceSpeakers>>>();
    vi.mocked(scopedVoiceDevices).mockReturnValue(devices.promise);
    vi.mocked(scopedVoiceState).mockReturnValue(state.promise);
    vi.mocked(scopedVoiceSpeakers).mockReturnValue(speakers.promise);
    const loading = loadScopedVoiceDevices(store);
    const reading = refreshScopedVoiceState(store);
    const hearing = refreshScopedVoiceSpeakers(store);
    switchAwayAndBack(store);

    devices.resolve({
      inputs: [],
      outputs: [],
      selectedInputDeviceId: null,
      selectedOutputDeviceId: null,
    });
    state.resolve(inChannel(LOUNGE_ID));
    speakers.resolve({
      spaceId: SPACE_ID,
      channelId: LOUNGE_ID,
      speakers: [{ accountId: "peer", deviceId: "phone" }],
    });
    await Promise.all([loading, reading, hearing]);
    expect(store.getState().devicesStatus).toBe("idle");
    expect(store.getState().devices).toBeNull();
    expect(store.getState().voice).toBeNull();
    expect(store.getState().speakers).toEqual(NO_SCOPED_VOICE_SPEAKERS);
  });

  it("keeps an old device refusal out of the new activation", async () => {
    const { store } = stores();
    const devices = deferred<Awaited<ReturnType<typeof scopedVoiceDevices>>>();
    vi.mocked(scopedVoiceDevices).mockReturnValue(devices.promise);
    const loading = loadScopedVoiceDevices(store);
    switchAwayAndBack(store);
    devices.reject({ code: "scoped_audio_unavailable", message: "" });
    await loading;
    expect(store.getState().devicesStatus).toBe("idle");
    expect(store.getState().devicesErrorCode).toBeNull();
  });

  it("still lands the answers of the activation that is current", async () => {
    const { store, queryStore } = stores(voiceState());
    const answer = deferred<ScopedVoiceState>();
    vi.mocked(scopedVoiceJoin).mockReturnValue(answer.promise);
    const { arbiter } = arbiterAnswering();
    const joining = joinScopedVoiceChannel(store, queryStore, SPACE_ID, LOUNGE_ID, arbiter);
    expect(store.getState().pending).toBe("join");
    answer.resolve(inChannel(LOUNGE_ID));
    await joining;
    expect(scopedVoiceJoin).toHaveBeenCalledWith(SPACE_ID, LOUNGE_ID);
    expect(store.getState().pending).toBeNull();
    expect(store.getState().voice?.channel?.channelId).toBe(LOUNGE_ID);
    expect(uiSound).toHaveBeenCalledWith("callJoin");

    const refusal = deferred<ScopedVoiceState>();
    vi.mocked(scopedVoiceSetFlags).mockReturnValue(refusal.promise);
    const muting = toggleScopedVoiceFlag(store, queryStore, "mute");
    refusal.reject({ code: "scoped_rejected", message: "" });
    await muting;
    expect(store.getState().pending).toBeNull();
    expect(store.getState().errorCode).toBe("scoped_rejected");
    // The activation's voice state, the call a locked app shows without a name, stays as it was.
    expect(store.getState().voice?.channel?.channelId).toBe(LOUNGE_ID);
  });
});
