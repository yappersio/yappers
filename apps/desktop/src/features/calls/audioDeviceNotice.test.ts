import { describe, expect, it } from "vitest";

import type { DmCallState } from "../../bridge/dmCallsBridge";
import type { AudioDeviceState, ScopedVoiceState } from "../../bridge/scopedVoiceBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import { IDLE_DM_CALL_STATE } from "../messages/calls/dmCallModel";
import { createDmCallStore, nextDmCallGeneration } from "../messages/calls/dmCallStore";
import { DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE } from "../scopedSpaces/scopedVoiceKeyBinding";
import { createScopedVoiceStore, nextScopedVoiceGeneration } from "../scopedSpaces/scopedVoiceStore";

import {
  AUDIO_DEVICE_NOTICE_GRACE_MS,
  type AudioDeviceNotice,
  audioDeviceNotice,
  watchAudioDevices,
} from "./audioDeviceNotice";

const SPACE = "1".repeat(64);
const LOUNGE = "2".repeat(64);

function voiceWith(deviceState: AudioDeviceState | null): ScopedVoiceState {
  return {
    channel:
      deviceState === null
        ? null
        : { spaceId: SPACE, channelId: LOUNGE, muted: false, deafened: false },
    mediaActive: deviceState !== null,
    mediaError: null,
    deviceState,
    call: { forwarded: false, relayingFor: 0, notice: null },
  } as ScopedVoiceState;
}

function harness() {
  const voice = createScopedVoiceStore();
  voice.getState().activateAccount("acc-1", DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE);
  const dmCall = createDmCallStore();
  dmCall.getState().activateAccount("acc-1");
  const notices: AudioDeviceNotice[] = [];
  const timers: { ms: number; run: () => void; cancelled: boolean }[] = [];
  const stop = watchAudioDevices({
    voice,
    dmCall,
    messages: () => enCatalog,
    notify: (notice) => notices.push(notice),
    after: (ms, run) => {
      const timer = { ms, run, cancelled: false };
      timers.push(timer);
      return () => {
        timer.cancelled = true;
      };
    },
  });
  return {
    notices,
    stop,
    voiceDevices: (deviceState: AudioDeviceState | null) =>
      voice.getState().applyVoice(nextScopedVoiceGeneration(), voiceWith(deviceState)),
    callDevices: (deviceState: AudioDeviceState | null) => {
      const state: DmCallState = {
        ...IDLE_DM_CALL_STATE,
        mediaActive: deviceState !== null && deviceState !== "lost",
        deviceState,
      };
      dmCall.getState().applyState(nextDmCallGeneration(), state);
    },
    /** Lets every grace period still waiting run out. */
    elapse: () => {
      for (const timer of timers.splice(0)) {
        expect(timer.ms).toBe(AUDIO_DEVICE_NOTICE_GRACE_MS);
        if (!timer.cancelled) timer.run();
      }
    },
    titles: () => notices.map((notice) => notice.title),
  };
}

describe("audioDeviceNotice", () => {
  it("warns of a loss and a stand-in, and cheers a return, in each language", () => {
    expect(audioDeviceNotice(enCatalog.calls, "lost")).toEqual({
      tone: "warning",
      title: enCatalog.calls.noticeAudioDeviceLost,
      dedupeKey: "audio-device:lost",
    });
    expect(audioDeviceNotice(enCatalog.calls, "fallback").tone).toBe("warning");
    expect(audioDeviceNotice(enCatalog.calls, "ready")).toMatchObject({
      tone: "positive",
      title: "Your audio device is back.",
    });
    expect(audioDeviceNotice(trCatalog.calls, "ready").title).toBe("Ses cihazın geri geldi.");
  });
});

describe("watchAudioDevices", () => {
  it("tells a loss that lasts, then the return of the devices", () => {
    const h = harness();
    h.voiceDevices("ready");
    h.voiceDevices("lost");
    expect(h.notices).toEqual([]);
    h.elapse();
    expect(h.titles()).toEqual([enCatalog.calls.noticeAudioDeviceLost]);
    h.voiceDevices("ready");
    expect(h.titles()).toEqual([
      enCatalog.calls.noticeAudioDeviceLost,
      enCatalog.calls.noticeAudioDeviceBack,
    ]);
    h.stop();
  });

  it("says nothing of a loss the backend recovered from within the grace period", () => {
    const h = harness();
    h.voiceDevices("ready");
    h.voiceDevices("lost");
    h.voiceDevices("ready");
    h.elapse();
    expect(h.notices).toEqual([]);
    h.stop();
  });

  it("tells the default standing in, and the selected device taken back", () => {
    const h = harness();
    h.voiceDevices("ready");
    h.voiceDevices("lost");
    h.voiceDevices("fallback");
    h.elapse();
    expect(h.titles()).toEqual([enCatalog.calls.noticeAudioDeviceFallback]);
    h.voiceDevices("ready");
    expect(h.titles()).toEqual([
      enCatalog.calls.noticeAudioDeviceFallback,
      enCatalog.calls.noticeAudioDeviceBack,
    ]);
    h.stop();
  });

  it("follows a DM call's devices the same way", () => {
    const h = harness();
    h.callDevices("ready");
    h.callDevices("lost");
    h.elapse();
    h.callDevices("ready");
    expect(h.titles()).toEqual([
      enCatalog.calls.noticeAudioDeviceLost,
      enCatalog.calls.noticeAudioDeviceBack,
    ]);
    h.stop();
  });

  it("forgets the devices of a call that ended, and tells nothing after the stop", () => {
    const h = harness();
    h.voiceDevices("lost");
    h.elapse();
    h.voiceDevices(null);
    // A new call starts on working devices: nothing came back.
    h.voiceDevices("ready");
    expect(h.titles()).toEqual([enCatalog.calls.noticeAudioDeviceLost]);
    h.voiceDevices("lost");
    h.stop();
    h.elapse();
    expect(h.notices).toHaveLength(1);
  });
});
