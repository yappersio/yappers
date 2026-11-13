// Space voice for the scoped preview backend: the `scoped_voice_*`
// commands, the global-shortcut plugin push-to-talk registers with, and the
// voice events. While this device is in a voice channel, `tick()` moves
// a scripted speaking set on (the preview calls it a few times a second), so
// speaking rings come and go; muted and deafened participants never speak,
// and neither does this device while muted or with push-to-talk released.
// The microphone test answers like the desktop: outside a call it runs on its
// own and may play back, in a call it follows the call and never plays back,
// and while it is on `tick()` sends a scripted input level.

import {
  refuse,
  scope,
  VOICE_CHANGED_EVENT,
  VOICE_SPEAKING_EVENT,
} from "./scoped-context.mjs";
import { permissionsOf } from "./scoped-state.mjs";

const VOICE_LEVEL_EVENT = "scoped-voice-level";
const VOICE_MIC_TEST_EVENT = "scoped-voice-mic-test";

/** How many levels one `tick()` sends, and how far apart, so the meter moves between ticks. */
const LEVELS_PER_TICK = 5;
const LEVEL_SPACING_MS = 130;

/** How long a fresh join's links stay dialing before they connect. */
const LINK_SETUP_MS = 900;

const INPUT_DEVICES = [
  {
    deviceId: "{0.0.1.00000000}.{realtek-mic}",
    name: "Microphone (Realtek(R) Audio)",
    isDefault: true,
  },
  { deviceId: "{0.0.1.00000000}.{shure-mv7}", name: "Shure MV7", isDefault: false },
  {
    deviceId: "{0.0.1.00000000}.{wh1000xm4-mic}",
    name: "Headset Microphone (WH-1000XM4)",
    isDefault: false,
  },
];

const OUTPUT_DEVICES = [
  {
    deviceId: "{0.0.0.00000000}.{realtek-speakers}",
    name: "Speakers (Realtek(R) Audio)",
    isDefault: true,
  },
  { deviceId: "{0.0.0.00000000}.{wh1000xm4}", name: "Headphones (WH-1000XM4)", isDefault: false },
  {
    deviceId: "{0.0.0.00000000}.{lg-monitor}",
    name: "LG ULTRAGEAR (NVIDIA High Definition Audio)",
    isDefault: false,
  },
];

/** Who speaks, frame by frame: indexes into the channel's other speaking-capable participants, or `"local"`. */
const SPEAKING_FRAMES = [[0], [0], [0, "local"], [1], [], [0], ["local"], [1, 0], [], [0]];
/**
 * A wider churn table for a storm-sized roster (round 5, item 6: P3's and
 * P5's 25-participant checks): `SPEAKING_FRAMES` only ever names indices 0
 * and 1, so a large roster would show speaking rings on just two of its
 * other participants. Used only once the channel has more other
 * speaking-capable participants than any hand-written world ever has
 * (`STORM_OTHERS_THRESHOLD`), so no existing world's captured frame moves.
 */
const STORM_SPEAKING_FRAMES = [
  [0, 5, 11],
  [1, 6, 12],
  [2, 7, 13],
  [3, 8, 14],
  [4, 9, 15],
  [5, 10, 16],
  [6, 11, 17],
  [7, 12, 18],
  [8, 13, 19],
  [9, 14, 20],
  [10, 15, 21],
  [11, 16, 22],
  [12, 17, 23],
  [13, 18, 0],
  [14, 19, 1],
  [15, 20, 2],
];
/** Above this many other speaking-capable participants, `tick()` uses `STORM_SPEAKING_FRAMES` instead of `SPEAKING_FRAMES`. */
const STORM_OTHERS_THRESHOLD = 10;

const NOBODY_SPEAKING = { spaceId: null, channelId: null, speakers: [] };

/** `commands` answers the voice commands; `tick()` moves the speaking set on. */
export function voiceBackend(context) {
  const { state } = context;
  if (state.voice.channel) Object.assign(state.voice.channel, {
    joinId: context.nextId("voice-join").slice(0, 32), video: false, canShare: true,
  });
  let frame = 0;
  let levelStep = 0;
  let speaking = NOBODY_SPEAKING;

  function isLocalDevice(participant) {
    return (
      participant.accountId === context.localAccountId() &&
      participant.deviceId === context.localDeviceId()
    );
  }

  function voiceChannel(spaceId, channelId) {
    const space = context.memberSpace(spaceId);
    const channel = context.channel(space, channelId);
    if (channel.channelType !== "voice") refuse("scoped_rejected");
    return { space, channel };
  }

  /** The channel this device is in, with its record and this device's participant row. */
  function current() {
    const joined = state.voice.channel;
    if (joined === null) return null;
    const space = state.spaces.find((candidate) => candidate.spaceId === joined.spaceId);
    const channel = space?.channels.find((candidate) => candidate.channelId === joined.channelId);
    if (channel === undefined) return null;
    return { space, channel, self: channel.participants.find(isLocalDevice) ?? null };
  }

  let mobileKey = null, mobileSession = 0, speaker = false;
  function mobileAudio() {
    const dm = context.dmCallAudio?.();
    const key = state.voice.channel?.joinId ?? dm?.key ?? null;
    if (key !== mobileKey) { mobileKey = key; mobileSession++; }
    const active = state.voice.channel !== null || dm?.active === true;
    const muted = state.voice.mobileMuted ?? state.voice.channel?.muted ?? dm?.muted ?? false;
    return { supported: true, active, sessionKey: active ? mobileSession : null,
      route: speaker ? "speaker" : "earpiece", speaker, aecAvailable: true, aecEnabled: true,
      bluetoothPermissionNeeded: false, muted, idleMuted: false, serviceActive: active,
      notificationVisible: active, captureActive: active && !state.voice.mobileError,
      speechActivity: active ? 0 : null, error: state.voice.mobileError ?? null };
  }

  function stateView() {
    const voice = state.voice;
    return {
      channel: voice.channel === null ? null : { ...voice.channel },
      mediaActive: voice.channel !== null,
      mediaError: null,
      deviceState: voice.channel !== null ? "ready" : null,
      pushToTalk: voice.pushToTalk,
      transmitHeld: voice.transmitHeld,
      inputDeviceId: voice.inputDeviceId,
      outputDeviceId: voice.outputDeviceId,
      aiNoiseSuppression: voice.aiNoiseSuppression ?? true,
      inputSensitivity: voice.inputSensitivity ?? 0,
      call: { forwarded: false, relayingFor: 0, notice: null, ...voice.call },
    };
  }

  /** How the microphone test stands: in a call it follows the call and never plays back. */
  function micTestView() {
    const test = state.voice.micTest ?? { active: false, hearing: false };
    const inCall = state.voice.channel !== null;
    return {
      active: test.active,
      hearing: test.active && test.hearing && !inCall,
      source: test.active ? (inCall ? "call" : "device") : null,
      error: null,
    };
  }

  /** One scripted input level, moving smoothly; open once it passes the gate sensitivity. */
  function scriptedLevel(step) {
    const level = Math.min(1, Math.max(0, 0.42 + 0.3 * Math.sin(step / 3) + 0.08 * Math.sin(step * 1.7)));
    const rounded = Math.round(level * 1000) / 1000;
    return { level: rounded, open: rounded >= (state.voice.inputSensitivity ?? 0) / 100 };
  }

  /** A call that began or ended changes how an active microphone test stands. */
  function announceMicTest() {
    if (state.voice.micTest?.active === true) context.emit(VOICE_MIC_TEST_EVENT, micTestView());
  }

  function peerVolumes() {
    state.voice.peerVolumes ??= new Map();
    return state.voice.peerVolumes;
  }

  function linkFor(channel, participant, self) {
    if (isLocalDevice(participant) || self === null) return null;
    const joined = state.voice.channel;
    if (joined === null || joined.channelId !== channel.channelId) return null;
    // `voice-reconnecting` (scenarios.mjs) sets this ad-hoc field on one
    // participant to freeze its link mid-retry, since a real drop-and-retry
    // is not otherwise modelled here.
    if (participant.retrying !== undefined) return { state: "retrying", reason: participant.retrying };
    if (participant.unlinked === true) return null;
    if (state.voice.linking === true) return { state: "dialing" };
    return {
      state: "connected",
      path: participant.via === "relayed" ? "relayed" : "direct",
      initiator: participant.sinceMs <= self.sinceMs,
    };
  }

  function setSpeaking(next) {
    speaking = next;
    context.emit(VOICE_SPEAKING_EVENT, structuredClone(next));
  }

  /** Takes this device out of the channel it is in, invalidating that channel. */
  function leaveCurrent() {
    const joined = current();
    if (joined === null) return;
    joined.channel.participants = joined.channel.participants.filter(
      (participant) => !isLocalDevice(participant),
    );
    // Its other participants lose their live session with this device, so
    // the Space's presence changes too, not just the voice channel.
    context.invalidate(
      scope.channel(joined.space.spaceId, joined.channel.channelId),
      scope.spacePresence(joined.space.spaceId),
    );
  }

  function assertDevice(deviceId, devices) {
    if (deviceId !== null && !devices.some((device) => device.deviceId === deviceId)) {
      refuse("scoped_invalid_input");
    }
  }

  const commands = {
    "plugin:global-shortcut|register": () => null,
    "plugin:global-shortcut|unregister": () => null,
    scoped_voice_devices() {
      return {
        inputs: INPUT_DEVICES.map((device) => ({ ...device })),
        outputs: OUTPUT_DEVICES.map((device) => ({ ...device })),
        selectedInputDeviceId: state.voice.inputDeviceId,
        selectedOutputDeviceId: state.voice.outputDeviceId,
      };
    },
    scoped_voice_select_devices(args) {
      state.voice.mobileError = null; state.voice.mobileMuted = null; mobileSession++;
      assertDevice(args.inputDeviceId, INPUT_DEVICES);
      assertDevice(args.outputDeviceId, OUTPUT_DEVICES);
      state.voice.inputDeviceId = args.inputDeviceId;
      state.voice.outputDeviceId = args.outputDeviceId;
      return stateView();
    },
    mobile_audio_state: mobileAudio,
    mobile_audio_set_speaker(args) {
      if (mobileAudio().sessionKey !== args.expectedSessionKey) refuse("mobile_audio_state_changed");
      speaker = args.speaker; return mobileAudio();
    },
    scoped_voice_join(args) {
      const { space, channel } = voiceChannel(args.spaceId, args.channelId);
      context.requirePermission(space, "join_voice");
      // The one-call rule: a DM call holds the slot from its start (dm-call-backend.mjs).
      if (context.dmCallHoldsSlot?.() === true) refuse("already_in_call");
      if (context.offline) refuse("scoped_network_unavailable");
      const previous = state.voice.channel;
      leaveCurrent();
      const muted = previous?.muted ?? false;
      const deafened = previous?.deafened ?? false;
      channel.participants.push({
        accountId: context.localAccountId(),
        deviceId: context.localDeviceId(),
        muted,
        deafened,
        sinceMs: Date.now(),
        via: null,
      });
      state.voice.channel = {
        // As native: a camera join without stream standing joins with the camera off.
        joinId: context.nextId("voice-join").slice(0, 32), canShare: true,
        video: args.video === true &&
          permissionsOf(space, context.localAccountId()).includes("stream"),
        spaceId: space.spaceId,
        channelId: channel.channelId,
        muted,
        deafened,
      };
      state.voice.linking = true;
      context.invalidate(scope.channel(space.spaceId, channel.channelId));
      context.later(() => {
        state.voice.linking = false;
        context.emit(VOICE_CHANGED_EVENT, { kind: "links" });
        // Only now does this device have a live session with the other
        // participants: their presence link appears from this point on.
        context.invalidate(scope.spacePresence(space.spaceId));
      }, LINK_SETUP_MS);
      announceMicTest();
      return stateView();
    },
    scoped_voice_set_video(args) {
      if (state.voice.channel?.joinId !== args.joinId) refuse("scoped_rejected");
      if (args.video) context.requirePermission(current().space, "stream");
      state.voice.channel.video = args.video;
      const self = current().self;
      if (self) self.video = args.video;
      context.invalidate(scope.channel(current().space.spaceId, current().channel.channelId));
      context.emit(VOICE_CHANGED_EVENT, { kind: "state" });
      return stateView();
    },
    scoped_voice_leave() {
      leaveCurrent();
      state.voice.channel = null;
      state.voice.transmitHeld = false;
      setSpeaking(NOBODY_SPEAKING);
      announceMicTest();
      return stateView();
    },
    /** A preview-only way to show the V1 call notices, including the call the host ended. */
    preview_voice_call_notice(args) {
      state.voice.call = {
        forwarded: false,
        relayingFor: 0,
        ...state.voice.call,
        notice: args.notice,
      };
      if (args.leave === true) {
        leaveCurrent();
        state.voice.channel = null;
        state.voice.transmitHeld = false;
        setSpeaking(NOBODY_SPEAKING);
        announceMicTest();
      }
      context.emit(VOICE_CHANGED_EVENT, { kind: "state" });
      return stateView();
    },
    scoped_voice_set_flags(args) {
      const joined = current();
      if (joined === null) refuse("scoped_rejected");
      state.voice.channel = { ...state.voice.channel, muted: args.muted, deafened: args.deafened };
      if (joined.self !== null) {
        joined.self.muted = args.muted;
        joined.self.deafened = args.deafened;
      }
      context.invalidate(scope.channel(joined.space.spaceId, joined.channel.channelId));
      return stateView();
    },
    scoped_voice_set_push_to_talk(args) {
      state.voice.pushToTalk = args.enabled;
      state.voice.transmitHeld = false;
      return stateView();
    },
    scoped_voice_set_transmit(args) {
      const voice = state.voice;
      voice.transmitHeld = voice.pushToTalk && args.held;
      const open = voice.pushToTalk ? voice.transmitHeld : true;
      return { transmitting: voice.channel !== null && !voice.channel.muted && open };
    },
    scoped_voice_set_noise_suppression(args) {
      state.voice.aiNoiseSuppression = args.enabled;
      return stateView();
    },
    scoped_voice_set_input_sensitivity(args) {
      if (!Number.isInteger(args.percent) || args.percent < 0 || args.percent > 100) {
        refuse("scoped_invalid_input");
      }
      state.voice.inputSensitivity = args.percent;
      return stateView();
    },
    scoped_voice_mic_test(args) {
      state.voice.micTest = { active: args.active, hearing: args.active && args.hearing };
      return micTestView();
    },
    scoped_voice_peer_volumes() {
      return { volumes: [...peerVolumes().values()].map((volume) => ({ ...volume })) };
    },
    scoped_voice_set_peer_volume(args) {
      if (!Number.isInteger(args.gainPercent) || args.gainPercent < 0 || args.gainPercent > 200) {
        refuse("scoped_invalid_input");
      }
      const volume = { accountId: args.accountId, gainPercent: args.gainPercent, muted: args.muted };
      if (args.gainPercent === 100 && !args.muted) {
        peerVolumes().delete(args.accountId);
      } else {
        peerVolumes().set(args.accountId, volume);
      }
      return volume;
    },
    scoped_voice_state() {
      return stateView();
    },
    scoped_voice_participants(args) {
      const { channel } = voiceChannel(args.spaceId, args.channelId);
      const self = channel.participants.find(isLocalDevice) ?? null;
      return {
        participants: channel.participants.map((participant) => ({
          video: participant.video === true,
          accountId: participant.accountId,
          displayName: participant.displayName ?? null,
          deviceId: participant.deviceId,
          muted: participant.muted,
          deafened: participant.deafened,
          sinceMs: participant.sinceMs,
          isLocal: isLocalDevice(participant),
          link: linkFor(channel, participant, self),
          blocked: false,
        })),
      };
    },
    scoped_voice_speakers() {
      return structuredClone(speaking);
    },
    scoped_voice_try_another_route() {
      return state.voice.channel !== null && state.voice.call?.forwarded === true;
    },
  };

  return {
    commands,
    /** Moves the scripted speaking set one frame on, and sends the microphone test its levels. */
    tick() {
      if (state.voice.micTest?.active === true) {
        for (let index = 0; index < LEVELS_PER_TICK; index += 1) {
          context.later(() => {
            if (state.voice.micTest?.active !== true) return;
            levelStep += 1;
            context.emit(VOICE_LEVEL_EVENT, scriptedLevel(levelStep));
          }, index * LEVEL_SPACING_MS);
        }
      }
      const joined = current();
      if (joined === null) return;
      const voice = state.voice;
      const others = joined.channel.participants
        .filter((participant) => !isLocalDevice(participant))
        .filter((participant) => !participant.muted && !participant.deafened)
        .sort((left, right) => left.sinceMs - right.sinceMs);
      const localSpeaks =
        joined.self !== null &&
        !voice.channel.muted &&
        !voice.channel.deafened &&
        (!voice.pushToTalk || voice.transmitHeld);
      const frames = others.length > STORM_OTHERS_THRESHOLD ? STORM_SPEAKING_FRAMES : SPEAKING_FRAMES;
      const speakers = [];
      for (const slot of frames[frame % frames.length]) {
        const speaker = slot === "local" ? (localSpeaks ? joined.self : null) : others[slot];
        if (speaker !== undefined && speaker !== null) {
          speakers.push({ accountId: speaker.accountId, deviceId: speaker.deviceId });
        }
      }
      frame += 1;
      setSpeaking({
        spaceId: joined.space.spaceId,
        channelId: joined.channel.channelId,
        speakers,
      });
    },
  };
}
