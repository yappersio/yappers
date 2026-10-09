// Catalog for Space voice (plan 7.11, design-system 10.3): voice channels
// and their participants in the channel list, the voice stage (header,
// tiles, stage bar, not joined and empty), the voice session in the context
// column, the voice panel in the nav footer, the device and push-to-talk
// controls shared by the settings popover and the settings page's voice
// section, the media-error notices with what to do about each, the menu of a
// participant (volume, Mute for me) and the voice section's AI noise
// suppression and microphone test. Command refusals keep
// `scopedSpaces.errorMessage`, which covers `scoped_audio_unavailable` with
// the other closed scoped codes.

import type {
  ScopedVoiceCallNotice,
  ScopedVoiceMediaError,
} from "../../../bridge/scopedVoiceBridge";

export const voiceMessages = {
  // Channel list.
  joinChannel: (name: string) => `Join voice channel ${name}`,
  connectedChannel: (name: string) => `Voice channel ${name}, connected`,
  joiningChannel: (name: string) => `Joining voice channel ${name}\u2026`,
  participantsLabel: (name: string) => `In ${name}`,
  channelActions: (name: string) => `Actions for ${name}`,
  countIn: "in",
  joinHint: "Join",
  you: "You",
  youSuffix: "(you)",
  youTag: "You",
  speaking: "Speaking",
  muted: "Muted",
  deafened: "Deafened",
  listening: "Listening",
  linkConnecting: "Connecting\u2026",
  linkReconnecting: "Reconnecting\u2026",
  linkRelayed: (name: string) =>
    `Connected to ${name} through a relay, not directly; audio may lag.`,
  // A participant the local account blocked (plan slice S40): still in the channel, never played.
  blocked: "Blocked",
  blockedHint: "You blocked them, so you don't hear them.",

  // Voice stage.
  stageMeta: (count: number) => `Voice \u00b7 ${count} connected`,
  invite: "Invite",
  chat: "Chat",
  openChat: (channel: string) => `Chat: open #${channel}`,
  nowSpeaking: "Now speaking",
  live: "Live",
  liveFor: (minutes: number) =>
    minutes === 0
      ? "Live for under a minute"
      : minutes === 1
        ? "Live for 1 minute"
        : `Live for ${minutes} minutes`,
  inCallFor: (minutes: number) =>
    minutes === 0
      ? "In the call for under a minute"
      : minutes === 1
        ? "In the call for 1 minute"
        : `In the call for ${minutes} minutes`,
  stageMetaLoading: "Voice",
  kickerChannel: (number: string) => `VC ${number}`,
  kickerVoice: "Voice",
  participantsError: "Who is in this channel couldn't be loaded.",
  linkCountsList: (direct: number, relayed: number) =>
    relayed === 0
      ? `${direct} direct`
      : `${direct} direct, ${relayed} ${relayed === 1 ? "relay" : "relays"}`,
  onThisLine: (names: readonly string[], more: number, locale: string) => {
    const list = new Intl.ListFormat(locale, { type: "conjunction" }).format(
      more > 0 ? [...names, more === 1 ? "1 more" : `${more} more`] : names,
    );
    return `${list} ${names.length + more === 1 ? "is" : "are"} on this line`;
  },
  rttShort: (ms: number) => `${ms} ms`,
  rttAfterDot: (ms: number) => ` \u00b7 ${ms} ms`,
  pathSelf: "This device",
  pathDirect: "Direct",
  pathDirectRtt: (ms: number) => `Direct \u00b7 ${ms} ms`,
  pathRelayed: "Through a relay",
  pathRelayedRtt: (ms: number) => `Through a relay \u00b7 ${ms} ms`,
  pathRelayShort: "Relay",
  pathRelayShortRtt: (ms: number) => `Relay \u00b7 ${ms} ms`,
  viaRelay: "Via relay",
  relayedTag: "Relayed",
  relayNote: "Connected through a relay, not directly; audio may lag.",
  emptyTitle: "Nobody's here yet.",
  emptyDescription: "Join to start.",
  joinVoice: "Join voice",
  callControls: "Call controls",
  leaveShort: "Leave",
  youAreMuted: "You're muted",
  mutedHint: "you are muted",
  holdToSpeak: "hold to speak",
  modeKey: "Mode",
  noiseSuppressionKey: "Noise suppression",
  noiseSuppressionOn: "on",
  voiceActivityOn: "Voice activity \u00b7 push to talk is off",
  linkCounts: (direct: number, relayed: number) =>
    relayed === 0
      ? `${direct} direct`
      : `${direct} direct \u00b7 ${relayed} ${relayed === 1 ? "relay" : "relays"}`,

  // Voice session (context column).
  sessionTitle: "Voice session",
  sessionPeople: (count: number) => (count === 1 ? "1 person" : `${count} people`),
  linksTitle: "Links",
  connectedOf: (linked: number, total: number) => `${linked}/${total}`,
  connectedWord: "connected",
  perPeerHeading: "Per peer",
  yourAudioHeading: "Your audio",
  latencyKey: "Latency",
  nodeLabel: (code: string) => `Node ${code}`,
  connectionHeading: "Connection",
  audioHeading: "Audio",
  joinedAt: (time: string) => `Joined ${time}`,
  relayNoticeTitle: "Through a relay",

  // Encryption statements (owner decision 2026-09-26, D2 flipped: shown as the concepts draw them,
  // only where true). Voice media frames are end-to-end encrypted; relays forward sealed packets.
  // A protocol constant: every live session encodes Opus, mono, 48 kHz (hub-audio
  // src/live_codec.rs). The bitrate adapts and is not reported, so it is never shown.
  codec: "Opus 48 kHz",
  codecCode: "opus \u00b7 48 kHz",
  e2eeShort: "E2EE",
  e2eeLong: "End-to-end encrypted",
  e2eeAudioShort: "E2EE audio",
  e2eeAudio: "End-to-end encrypted audio",
  e2eeTopic: "end-to-end encrypted",
  e2eeWord: "Encrypted",
  e2eeVoiceHint: "Voice is end-to-end encrypted",
  sealedRelays: "Relays forward sealed packets only",
  relayNodeHint: "Relay \u00b7 forwards encrypted packets only",
  tileRelayHint: (look: "night" | "lens") =>
    look === "night"
      ? "No direct path yet \u00b7 audio stays end-to-end encrypted"
      : "No direct path yet. Audio stays end-to-end encrypted.",
  panelRelayHintSealed: (name: string) =>
    `No direct path to ${name} yet \u2014 audio goes through a relay and stays end-to-end encrypted`,
  sessionRelayLead: (names: readonly string[], locale: string, look: "relay" | "lens") => {
    const list = new Intl.ListFormat(locale, { type: "conjunction" }).format(names);
    const verb = names.length === 1 ? "is" : "are";
    return look === "lens"
      ? `${list} ${verb} reached through a relay until a direct path opens.`
      : `${list} ${verb} reached through a relay.`;
  },
  sessionRelayBody: (look: "relay" | "lens") =>
    look === "lens"
      ? "Audio stays end-to-end encrypted."
      : "Audio stays end-to-end encrypted; the relay forwards packets it can't read.",

  // Voice panel.
  panelLabel: "Voice",
  connected: "Voice connected",
  joining: "Connecting\u2026",
  connectedNoAudio: "Connected without audio",
  channelInSpace: (channel: string, space: string) => `${channel} / ${space}`,
  placeSeparator: " / ",
  openStage: (place: string) => `${place}. Open the voice stage`,
  relayChip: (count: number) => (count === 1 ? "1 relay" : `${count} relays`),
  relayedChip: (count: number) => `${count} relayed`,
  relayPeer: (name: string) => `${name} via relay`,
  pttShort: "PTT",
  pingLabel: (ms: number) => `Slowest round trip in this call: ${ms} ms`,
  pingHint: "The slowest round trip between this device and the others in the call.",
  relayChipLabel: (count: number) =>
    count === 1
      ? "1 participant connected through a relay"
      : `${count} participants connected through a relay`,
  relayChipHint: "Connected through a relay, not directly; audio may lag.",
  mute: "Mute",
  deafen: "Deafen",
  settings: "Voice settings",
  closeSettings: "Close voice settings",
  pushToTalkHint: (key: string) => `Push to talk: hold ${key}`,
  transmitting: "Transmitting",
  retryMedia: "Try again",
  // Large calls (P-VOICE-FORWARDERS).
  relayingFor: (count: number) =>
    count === 1 ? "Relaying audio for 1 person" : `Relaying audio for ${count} people`,
  tryAnotherRoute: "Try another route",
  callNotice: (notice: ScopedVoiceCallNotice): string => {
    switch (notice) {
      case "full":
        return "This call is full (75 people).";
      case "full_capacity":
        return "This call is full: its members' connections can't carry more people.";
      case "needs_update":
        return "Someone in this call needs to update Yappers before more people can join.";
      case "struggling":
        return "Your connection is struggling: you hear fewer people at once.";
      case "reconnecting":
        return "Reconnecting audio\u2026";
    }
  },
  mediaError: (code: ScopedVoiceMediaError): string => {
    switch (code) {
      case "unsupported":
        return "Voice isn't supported on this device yet.";
      case "device_unavailable":
        return "Your microphone or speaker isn't available. Choose another device.";
      case "permission_denied":
        return "Yappers isn't allowed to use your microphone. Allow microphone access in your system's privacy settings, then try again.";
      case "device_busy":
        return "Another app is using your audio device. Close it or choose another device.";
      case "audio_failed":
        return "Audio stopped working. Try again or choose another device.";
      case "session_busy":
        return "A call is using your audio. End the call, then try again.";
      case "media_ended":
        return "Voice audio stopped. Try again to reconnect your devices.";
    }
  },

  // Devices and push-to-talk (settings popover and settings section).
  inputDevice: "Input device",
  outputDevice: "Output device",
  systemDefault: "System default",
  defaultDevice: (name: string) => `${name} (default)`,
  unnamedDevice: "Unnamed device",
  unavailableDevice: "Unavailable device",
  unavailableDeviceHint: "This device isn't connected. Choose another one.",
  devicesLoading: "Loading audio devices\u2026",
  devicesUnavailable: "Audio device list unavailable",
  inputMode: "Input mode",
  voiceActivity: "Voice activity",
  pushToTalk: "Push to talk",
  pushToTalkKey: "Push-to-talk key",
  pushToTalkKeyHint: "Press the button, then the key to hold while you talk.",
  pushToTalkOff: "Choose Push to talk to use a key.",
  recordKey: "Choose a key",
  recordingKey: "Press a key\u2026 (Esc cancels)",
  clearKey: "Clear",
  globalShortcut: "Also while Yappers isn't focused",
  globalShortcutHint: "Other apps don't receive this key while it's in use.",
  globalShortcutActive: "Works in every app while you're in a voice channel.",
  globalShortcutFailed: (key: string) =>
    `${key} couldn't be registered for every app; push to talk works only while Yappers is focused. Choose another key to try again.`,
  modifierCtrl: "Ctrl",
  modifierAlt: "Alt",
  modifierShift: "Shift",
  modifierMeta: "Win",
  keyName: (code: string, fallback: string): string => {
    switch (code) {
      // The key's symbol differs by layout, and a lone backtick is hard to read.
      case "Backquote":
        return "Key below Esc";
      case "Space":
        return "Space";
      case "Enter":
      case "NumpadEnter":
        return "Enter";
      case "Tab":
        return "Tab";
      case "Backspace":
        return "Backspace";
      case "CapsLock":
        return "Caps Lock";
      case "Insert":
        return "Insert";
      case "Delete":
        return "Delete";
      case "Home":
        return "Home";
      case "End":
        return "End";
      case "PageUp":
        return "Page Up";
      case "PageDown":
        return "Page Down";
      case "ArrowUp":
        return "Up arrow";
      case "ArrowDown":
        return "Down arrow";
      case "ArrowLeft":
        return "Left arrow";
      case "ArrowRight":
        return "Right arrow";
      default:
        return fallback;
    }
  },

  // Per-person volume (test round 1, T12): the menu of a voice participant. Kept on this device
  // only; the other person is never told.
  participantActions: (name: string) => `Actions for ${name}`,
  participantVolume: "Volume",
  participantVolumeValue: (percent: number) => `${percent}%`,
  muteForMe: "Mute for me",
  unmuteForMe: "Unmute for me",
  mutedForMe: "Muted for you",
  volumeNotKept: "This volume applies now, but couldn't be saved on this device.",
  volumeRefused: "The volume couldn't be changed.",

  // AI noise suppression and the microphone test (test round 1, T17 and T27), in the voice settings.
  aiNoiseSuppression: "AI noise suppression",
  aiNoiseSuppressionHint:
    "Filters keyboard clicks, fans and other background noise out of your microphone before your voice is sent. It runs on this device.",
  micTestTitle: "Microphone test",
  micTestDescription:
    "Speak to see how loud your microphone is. Nothing you say here is sent to anyone.",
  micLevel: "Input level",
  micTestStarting: "Starting the microphone…",
  micTestListening: "Listening to your microphone.",
  micTestInCall: "You're in a call, so the meter shows your microphone in the call.",
  micTestMuted: "You're muted in the call, so nothing is sent and the meter stays still.",
  micTestFailed: "The microphone test couldn't use your devices.",
  inputSensitivity: "Input sensitivity",
  inputSensitivityHint:
    "Sounds quieter than the line on the meter aren't sent. Leave it off to send everything.",
  sensitivityValue: (percent: number) => (percent === 0 ? "Off" : `${percent}%`),
  hearMyself: "Hear myself",
  hearMyselfHint:
    "Plays your processed microphone back on your speaker, so you can judge the noise suppression. Use headphones to avoid an echo.",
  hearMyselfInCall: "Not available during a call, which is using your microphone.",
} as const;
