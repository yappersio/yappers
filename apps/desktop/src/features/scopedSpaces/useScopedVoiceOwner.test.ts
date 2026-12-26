import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedVoiceParticipants,
  scopedVoiceSpeakers,
  scopedVoiceState,
  type ScopedVoiceChangedEvent,
  type ScopedVoicePeerVolume,
  type ScopedVoiceSpeakers,
  type ScopedVoiceState,
} from "../../bridge/scopedVoiceBridge";

import { scopedVoiceParticipantsKey } from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE } from "./scopedVoiceKeyBinding";
import { createScopedVoicePeerVolumesStore } from "./scopedVoicePeerVolumes";
import { createScopedVoiceStore, NO_SCOPED_VOICE_SPEAKERS } from "./scopedVoiceStore";
import { createScopedVoiceOwner } from "./useScopedVoiceOwner";

vi.mock("../../bridge/scopedVoiceBridge", () => ({
  listenForScopedVoiceChanges: vi.fn(),
  listenForScopedVoiceSpeaking: vi.fn(),
  scopedVoiceDevices: vi.fn(),
  scopedVoiceJoin: vi.fn(),
  scopedVoiceLeave: vi.fn(),
  scopedVoiceParticipants: vi.fn(),
  scopedVoicePeerVolumes: vi.fn(),
  scopedVoiceSelectDevices: vi.fn(),
  scopedVoiceSetFlags: vi.fn(),
  scopedVoiceSetPushToTalk: vi.fn(),
  scopedVoiceSetTransmit: vi.fn(),
  scopedVoiceSpeakers: vi.fn(),
  scopedVoiceState: vi.fn(),
}));
vi.mock("../../bridge/globalShortcutBridge", () => ({
  registerGlobalShortcut: vi.fn(),
  unregisterGlobalShortcut: vi.fn(),
}));

const SPACE_ID = "1".repeat(64);
const CHANNEL_ID = "2".repeat(64);
const ACCOUNT_ID = "3".repeat(64);
const DEVICE_ID = "4".repeat(64);

const joined: ScopedVoiceState = {
  channel: { joinId: "1".repeat(32), video: false, canShare: true,
    spaceId: SPACE_ID, channelId: CHANNEL_ID, muted: false, deafened: false },
  mediaActive: true,
  mediaError: null,
  deviceState: "ready",
  pushToTalk: false,
  transmitHeld: false,
  inputDeviceId: null,
  outputDeviceId: null,
  aiNoiseSuppression: true,
  inputSensitivity: 0,
  systemEcho: null,
  call: { forwarded: false, relayingFor: 0, notice: null },
};

const speaking: ScopedVoiceSpeakers = {
  spaceId: SPACE_ID,
  channelId: CHANNEL_ID,
  speakers: [{ accountId: ACCOUNT_ID, deviceId: DEVICE_ID }],
};

const louder: ScopedVoicePeerVolume = { accountId: ACCOUNT_ID, gainPercent: 150, muted: false };

function harness() {
  const store = createScopedVoiceStore();
  const queryStore = createScopedSpaceQueryStore();
  const volumes = createScopedVoicePeerVolumesStore();
  const readVolumes = vi.fn<() => Promise<ScopedVoicePeerVolume[]>>().mockResolvedValue([louder]);
  let onChanged: (event: ScopedVoiceChangedEvent) => void = () => {};
  let onSpeaking: (speakers: ScopedVoiceSpeakers) => void = () => {};
  const unlistenChanges = vi.fn();
  const unlistenSpeaking = vi.fn();
  const owner = createScopedVoiceOwner({
    store,
    queryStore,
    volumes,
    listenChanges: (handler) => {
      onChanged = handler;
      return Promise.resolve(unlistenChanges);
    },
    listenSpeaking: (handler) => {
      onSpeaking = handler;
      return Promise.resolve(unlistenSpeaking);
    },
    readShortcut: () => DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE,
    readVolumes,
  });
  return {
    store,
    queryStore,
    volumes,
    readVolumes,
    owner,
    unlistenChanges,
    unlistenSpeaking,
    changed: (event: ScopedVoiceChangedEvent) => onChanged(event),
    speak: (speakers: ScopedVoiceSpeakers) => onSpeaking(speakers),
  };
}

/** Lets every pending promise settle. */
async function flush() {
  await new Promise((resolve) => setTimeout(resolve, 0));
}

beforeEach(() => {
  vi.mocked(scopedVoiceState).mockReset().mockResolvedValue(joined);
  vi.mocked(scopedVoiceSpeakers).mockReset().mockResolvedValue(NO_SCOPED_VOICE_SPEAKERS);
  vi.mocked(scopedVoiceParticipants).mockReset().mockResolvedValue({ participants: [] });
});

describe("createScopedVoiceOwner", () => {
  it("activates the account and reads the voice state and speakers once subscribed", async () => {
    const { store, owner } = harness();
    owner.start("acc-1");
    expect(store.getState().accountId).toBe("acc-1");
    await flush();
    expect(scopedVoiceState).toHaveBeenCalledTimes(1);
    expect(scopedVoiceSpeakers).toHaveBeenCalledTimes(1);
    expect(store.getState().voice).toEqual(joined);
  });

  it("reads the people's volumes once for the account and forgets them with it", async () => {
    const { volumes, readVolumes, owner } = harness();
    owner.start("acc-1");
    expect(volumes.getState().accountId).toBe("acc-1");
    expect(volumes.getState().status).toBe("loading");
    await flush();
    expect(readVolumes).toHaveBeenCalledTimes(1);
    expect(volumes.getState().status).toBe("ready");
    expect(volumes.getState().volumes).toEqual({
      [ACCOUNT_ID]: { gainPercent: 150, muted: false },
    });

    // Another account starts from nothing until its own volumes are read.
    owner.start("acc-2");
    expect(volumes.getState().accountId).toBe("acc-2");
    expect(volumes.getState().volumes).toEqual({});
    await flush();
    expect(readVolumes).toHaveBeenCalledTimes(2);
  });

  it("reads the state again on a state change and the local channel's participants on a links change", async () => {
    const { queryStore, owner, changed } = harness();
    owner.start("acc-1");
    await flush();
    queryStore.getState().replace(scopedVoiceParticipantsKey(SPACE_ID, CHANNEL_ID), {
      kind: "voiceParticipants",
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      status: "ready",
      participants: [],
      requestGeneration: 0,
      errorCode: null,
    });

    changed({ kind: "state" });
    await flush();
    expect(scopedVoiceState).toHaveBeenCalledTimes(2);

    changed({ kind: "links" });
    await flush();
    expect(scopedVoiceParticipants).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID);
  });

  it("follows the speaking set event by event", async () => {
    const { store, owner, speak } = harness();
    owner.start("acc-1");
    await flush();
    speak(speaking);
    expect(store.getState().speakers).toEqual(speaking);
    speak(NO_SCOPED_VOICE_SPEAKERS);
    expect(store.getState().speakers).toEqual(NO_SCOPED_VOICE_SPEAKERS);
  });

  it("stops listening on stop and ignores events after it", async () => {
    const { store, owner, speak, unlistenChanges, unlistenSpeaking } = harness();
    owner.start("acc-1");
    await flush();
    owner.stop();
    expect(unlistenChanges).toHaveBeenCalledTimes(1);
    expect(unlistenSpeaking).toHaveBeenCalledTimes(1);
    speak(speaking);
    expect(store.getState().speakers).toEqual(NO_SCOPED_VOICE_SPEAKERS);
  });
});
