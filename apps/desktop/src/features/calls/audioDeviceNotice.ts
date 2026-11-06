// The audio devices of a running call (owner bug 2026-10-03: a sound card turned off and on, or a
// changed input, cut the call and its screen share). The backend now keeps a call's devices open
// on its media: a lost device leaves the call running silent while it tries again, and a selected
// device that is missing gives way to the system default until it is back. The person is told so
// in a quiet notice, never a modal: when the devices are lost, when the default stands in, and
// when they are back. A loss the backend recovers from within a moment -- a changed system
// default reopens at once -- is not worth a notice, so a loss is told only once it lasted
// `AUDIO_DEVICE_NOTICE_GRACE_MS`. One device holds one call, a voice channel's or a DM call's, so
// the state followed is whichever of the two has media.

import type { AudioDeviceState } from "../../bridge/scopedVoiceBridge";
import type { MessageCatalog } from "../../i18n/types";
import type { DmCallStore } from "../messages/calls/dmCallStore";
import type { ScopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";

/** How long devices stay lost or replaced before the person is told. */
export const AUDIO_DEVICE_NOTICE_GRACE_MS = 1_500;

export interface AudioDeviceNotice {
  tone: "warning" | "positive";
  title: string;
  dedupeKey: string;
}

export interface AudioDeviceNoticeDependencies {
  voice: ScopedVoiceStore;
  dmCall: DmCallStore;
  messages(): MessageCatalog;
  notify(notice: AudioDeviceNotice): void;
  /** Runs `run` after `ms`; the returned function cancels it. */
  after(ms: number, run: () => void): () => void;
}

/** The notice for devices that came to stand as `state`. */
export function audioDeviceNotice(
  text: MessageCatalog["calls"],
  state: AudioDeviceState,
): AudioDeviceNotice {
  switch (state) {
    case "lost":
      return { tone: "warning", title: text.noticeAudioDeviceLost, dedupeKey: "audio-device:lost" };
    case "fallback":
      return {
        tone: "warning",
        title: text.noticeAudioDeviceFallback,
        dedupeKey: "audio-device:fallback",
      };
    case "no_microphone":
      return { tone: "warning", title: text.noticeNoMicrophone,
        dedupeKey: "audio-device:no-microphone" };
    case "ready":
      return { tone: "positive", title: text.noticeAudioDeviceBack, dedupeKey: "audio-device:back" };
  }
}

/** Follows the call's devices until the returned stop is called. */
export function watchAudioDevices(deps: AudioDeviceNoticeDependencies): () => void {
  /** What the person was last told; `ready` until a loss was told. */
  let told: AudioDeviceState = "ready";
  let pending: { state: AudioDeviceState; cancel: () => void } | null = null;

  function cancelPending() {
    pending?.cancel();
    pending = null;
  }

  function tell(state: AudioDeviceState) {
    told = state;
    deps.notify(audioDeviceNotice(deps.messages().calls, state));
  }

  function look() {
    const state =
      deps.voice.getState().voice?.deviceState ?? deps.dmCall.getState().state.deviceState;
    if (state === null) {
      // The call ended: nothing more to tell of its devices.
      cancelPending();
      told = "ready";
      return;
    }
    if (state === told) {
      cancelPending();
      return;
    }
    if (state === "ready") {
      cancelPending();
      tell("ready");
      return;
    }
    if (pending?.state === state) return;
    cancelPending();
    pending = {
      state,
      cancel: deps.after(AUDIO_DEVICE_NOTICE_GRACE_MS, () => {
        pending = null;
        tell(state);
      }),
    };
  }

  look();
  const unsubscribeVoice = deps.voice.subscribe(look);
  const unsubscribeDmCall = deps.dmCall.subscribe(look);
  return () => {
    cancelPending();
    unsubscribeVoice();
    unsubscribeDmCall();
  };
}
