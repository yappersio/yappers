import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedVoiceDevices,
  scopedVoiceJoin,
  scopedVoiceLeave,
  scopedVoiceParticipants,
  scopedVoiceSelectDevices,
  scopedVoiceSetFlags,
  scopedVoiceSetPushToTalk,
  scopedVoiceSetTransmit,
  scopedVoiceState,
  type ScopedVoiceState,
} from "../../bridge/scopedVoiceBridge";

import { scopedVoiceParticipantsKey } from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import {
  joinScopedVoiceChannel,
  leaveScopedVoiceChannel,
  loadScopedVoiceDevices,
  refreshScopedVoiceState,
  retryScopedVoiceMedia,
  selectScopedVoiceDevices,
  sendScopedVoiceTransmit,
  setScopedVoicePushToTalk,
  setScopedVoiceShortcut,
  toggleScopedVoiceFlag,
} from "./scopedVoiceActions";
import { DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE } from "./scopedVoiceKeyBinding";
import { createScopedVoiceStore, nextScopedVoiceGeneration } from "./scopedVoiceStore";

vi.mock("../../bridge/scopedVoiceBridge", () => ({
  scopedVoiceDevices: vi.fn(),
  scopedVoiceJoin: vi.fn(),
  scopedVoiceLeave: vi.fn(),
  scopedVoiceParticipants: vi.fn(),
  scopedVoiceSelectDevices: vi.fn(),
  scopedVoiceSetFlags: vi.fn(),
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
    pushToTalk: false,
    transmitHeld: false,
    inputDeviceId: null,
    outputDeviceId: null,
    ...overrides,
  };
}

function inChannel(
  channelId: string,
  flags: { muted: boolean; deafened: boolean } = { muted: false, deafened: false },
  overrides: Partial<ScopedVoiceState> = {},
): ScopedVoiceState {
  return voiceState({
    channel: { spaceId: SPACE_ID, channelId, ...flags },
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
  vi.mocked(scopedVoiceSetPushToTalk).mockReset();
  vi.mocked(scopedVoiceSetTransmit).mockReset().mockResolvedValue({ transmitting: true });
  vi.mocked(scopedVoiceState).mockReset();
});

describe("joinScopedVoiceChannel", () => {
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
    expect(scopedVoiceJoin).toHaveBeenCalledTimes(1);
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
