// Space voice for the scoped preview backend: the ten `scoped_voice_*`
// commands, the global-shortcut plugin push-to-talk registers with, and the
// two voice events. While this device is in a voice channel, `tick()` moves
// a scripted speaking set on (the preview calls it a few times a second), so
// speaking rings come and go; muted and deafened participants never speak,
// and neither does this device while muted or with push-to-talk released.

import {
  refuse,
  scope,
  VOICE_CHANGED_EVENT,
  VOICE_SPEAKING_EVENT,
} from "./scoped-context.mjs";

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
  let frame = 0;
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

  function stateView() {
    const voice = state.voice;
    return {
      channel: voice.channel === null ? null : { ...voice.channel },
      mediaActive: voice.channel !== null,
      mediaError: null,
      pushToTalk: voice.pushToTalk,
      transmitHeld: voice.transmitHeld,
      inputDeviceId: voice.inputDeviceId,
      outputDeviceId: voice.outputDeviceId,
    };
  }

  function linkFor(channel, participant, self) {
    if (isLocalDevice(participant) || self === null) return null;
    const joined = state.voice.channel;
    if (joined === null || joined.channelId !== channel.channelId) return null;
    // `voice-reconnecting` (scenarios.mjs) sets this ad-hoc field on one
    // participant to freeze its link mid-retry, since a real drop-and-retry
    // is not otherwise modelled here.
    if (participant.retrying !== undefined) return { state: "retrying", reason: participant.retrying };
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
      assertDevice(args.inputDeviceId, INPUT_DEVICES);
      assertDevice(args.outputDeviceId, OUTPUT_DEVICES);
      state.voice.inputDeviceId = args.inputDeviceId;
      state.voice.outputDeviceId = args.outputDeviceId;
      return stateView();
    },
    scoped_voice_join(args) {
      const { space, channel } = voiceChannel(args.spaceId, args.channelId);
      context.requirePermission(space, "join_voice");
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
      return stateView();
    },
    scoped_voice_leave() {
      leaveCurrent();
      state.voice.channel = null;
      state.voice.transmitHeld = false;
      setSpeaking(NOBODY_SPEAKING);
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
    scoped_voice_state() {
      return stateView();
    },
    scoped_voice_participants(args) {
      const { channel } = voiceChannel(args.spaceId, args.channelId);
      const self = channel.participants.find(isLocalDevice) ?? null;
      return {
        participants: channel.participants.map((participant) => ({
          accountId: participant.accountId,
          displayName: null,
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
  };

  return {
    commands,
    /** Moves the scripted speaking set one frame on; a no-op outside a voice channel. */
    tick() {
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
