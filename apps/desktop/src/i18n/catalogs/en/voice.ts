import { commandErrorMessage } from "../../commandErrors";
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
  joinWithCamera: "Join with camera",
  joinVideo: "Join video call",
  previousCameras: "Previous",
  nextCameras: "Next",
  cameraPage: (page: number, pages: number) => `${page} / ${pages}`,
  cameraFocus: (name: string) => `Enlarge ${name}'s camera`,
  cameraUnfocus: (name: string) => `Shrink ${name}'s camera`,
  callPeople: (count: number) =>
    count === 1 ? "1 person in this call" : `${count} people in this call`,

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
  /** A card's state chip, where the room is one compact line. */
  mutedShort: "Mic muted",
  deafened: "Deafened",
  cameraOn: "Camera on",
  listening: "Listening",
  linkConnecting: "Connecting\u2026",
  connectionLostReconnecting: "Connection lost, reconnecting…",
  linkReconnecting: "Reconnecting\u2026",
  // A participant the local account blocked (plan slice S40): still in the channel, never played.
  blocked: "Blocked",
  blockedHint: "You blocked them, so you don't hear them.",

  // Voice stage.
  stageMeta: (count: number) => `Voice \u00b7 ${count} connected`,
  // Before this device joins, the count is who is there, never a connection of its own.
  stageMetaHere: (count: number) =>
    count === 1 ? "Voice \u00b7 1 person here" : `Voice \u00b7 ${count} people here`,
  // The call stage's tiles and cards (M6).
  screenOf: (name: string) => `${name}'s screen`,
  watch: "Watch",
  switchStream: "Switch",
  ownScreen: "You're sharing your screen",
  screenPaused: "Video paused to keep the call smooth",
  cannotPlay: "This device can't play this video",
  streamerFull: "The streamer's connection can't take more viewers right now. Trying again…",
  shownInCallPanel: "Shown in the call panel",
  statsTitle: "Stream stats",
  statsReceived: (fps: number) => `Received: ${fps} fps`,
  statsDecoded: (fps: number) => `Decoded: ${fps} fps`,
  statsDelay: (ms: number) => `Delay: about ${ms} ms`,
  statsDelayUnknown: "Delay: not measured",
  statsFrozen: (count: number, seconds: number) =>
    count === 0 ? "Frozen: never" : `Frozen: ${count} times, ${seconds} s`,
  statsPathUnknown: "Path: not measured",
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
  kickerVoice: "Voice",
  participantsError: "Who is in this channel couldn't be loaded.",
  rttShort: (ms: number) => `${ms} ms`,
  pathSelf: "This device",
  pathDirect: "Direct",
  pathDirectRtt: (ms: number) => `Direct \u00b7 ${ms} ms`,
  pathRelayed: "Through a relay",
  pathRelayedRtt: (ms: number) => `Through a relay \u00b7 ${ms} ms`,
  pathRelayShort: "Relay",
  viaRelay: "Via relay",
  emptyTitle: "Nobody's here yet.",
  emptyDescription: "Join to start.",
  joinVoice: "Join voice",
  callControls: "Call controls",
  leaveShort: "Leave",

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


  // Voice panel.
  panelLabel: "Voice",
  connected: "Voice connected",
  joining: "Connecting\u2026",
  connectedNoAudio: "Connected without audio",
  channelInSpace: (channel: string, space: string) => `${channel} / ${space}`,
  placeSeparator: " / ",
  openStage: (place: string) => `${place}. Open the voice stage`,
  pttShort: "PTT",
  pingLabel: (ms: number) => `Slowest round trip in this call: ${ms} ms`,
  pingHint: "The slowest delay to anyone in this call.",
  mute: "Mute",
  deafen: "Deafen",
  settings: "Voice settings",
  closeSettings: "Close voice settings",
  pushToTalkHint: (key: string) => `Push to talk: hold ${key}`,
  transmitting: "Transmitting",
  retryMedia: "Try again",
  openSettings: "Open Settings",
  // Large calls (P-VOICE-FORWARDERS).
  relayingFor: (count: number) =>
    count === 1 ? "Relaying audio for 1 person" : `Relaying audio for ${count} people`,
  tryAnotherRoute: "Try another route",
  callNotice: (notice: ScopedVoiceCallNotice): string => {
    switch (notice) {
      case "full":
        return "This call is full (75 people).";
      case "full_capacity":
        return "This call can't take more people right now.";
      case "needs_update":
        return "Someone here must update Yappers before more can join.";
      case "struggling":
        return "Your connection is struggling: you hear fewer people at once.";
      case "reconnecting":
        return "Reconnecting audio\u2026";
      case "links_down":
        return "Reconnecting\u2026";
      case "connection_lost":
        return "Call ended: connection lost";
    }
  },
  mediaError: (code: ScopedVoiceMediaError): string => commandErrorMessage("en", code, "voice.mediaError"),
  actionError: (code: string): string => commandErrorMessage("en", code, "voice.actionError"),

  // Devices and push-to-talk (settings popover and settings section).
  inputDevice: "Input device",
  outputDevice: "Output device",
  cameraDevice: "Camera",
  systemDefault: "System default",
  systemDefaultIs: (name: string) => `System default · ${name}`,
  systemDefaultNoMicrophone: "System default · no microphone",
  noMicrophone: "No microphone",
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
  globalShortcut: "Works in other apps too",
  globalShortcutHint: "Other apps don't receive this key while it's in use.",
  globalShortcutActive: "Works in every app while you're in a voice channel.",
  globalShortcutFailed: (key: string) =>
    `${key} couldn't be set for all apps; it works only in Yappers. Pick another key.`,
  modifierCtrl: "Ctrl",
  modifierAlt: "Alt",
  modifierShift: "Shift",
  modifierMeta: "Win",
  keyName: (code: string, fallback: string): string => {
    switch (code) {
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
  viewProfile: "View profile",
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
    "Removes keyboard, fan and other noise, on this device.",
  systemEcho: "Remove other apps' sound",
  systemEchoHint:
    "Keeps music and videos playing on this computer out of your microphone. A Mac asks for permission once.",
  micTestTitle: "Microphone test",
  micTestDescription:
    "Speak to check your mic. Nothing here is sent.",
  micLevel: "Input level",
  micTestStarting: "Starting the microphone…",
  micTestListening: "Listening to your microphone.",
  micTestInCall: "You're in a call; the meter shows your call mic.",
  micTestMuted: "You're muted in the call; nothing is sent.",
  micTestFailed: "The microphone test couldn't use your devices.",
  inputSensitivity: "Input sensitivity",
  inputSensitivityHint:
    "Sounds below the line aren't sent. Off sends everything.",
  sensitivityValue: (percent: number) => (percent === 0 ? "Off" : `${percent}%`),
  hearMyself: "Hear myself",
  hearMyselfHint:
    "Hear your mic as others will. Use headphones to avoid echo.",
  hearMyselfInCall: "Not available during a call.",

  // The soundboard (design 2026-11-18 soundboard.md section 6): the call bar's panel, the
  // playing chip, the voice settings' group, Space settings > Sounds and the upload dialog.
  soundboard: {
    open: "Soundboard",
    notAllowed: "Your role can't use the soundboard here.",
    packs: "Sound packs",
    tabSpace: "This Space",
    tabGroup: "This group",
    tabDefault: "Default",
    tabFavourites: "Favourites",
    // Whose sounds a tab holds and where a new one goes: a Space's pack is shared with everyone in it.
    thisSpace: "this Space",
    thisGroup: "this group",
    sharedIn: (place: string) => `Shared with everyone in ${place}`,
    defaultHint: "Built-in sounds, the same for everyone",
    favouritesHint: "Your starred sounds. Only you see this list.",
    addingTo: (place: string) => `Adding to ${place}. Everyone there can play it.`,
    addTo: (place: string) => `Add a sound to ${place}`,
    // "My sounds": the account's own library, playable in every Space and call.
    tabPersonal: "My sounds",
    personalHint: "Your own sounds. They play in every Space and call.",
    personalOff: "This Space has turned off personal sounds.",
    addingToPersonal: "Adding to My sounds. You can play it in every Space and call.",
    addToPersonal: "Add a sound to My sounds",
    emptyPersonal: "No sounds of your own yet",
    emptyPersonalHint: "Add one and play it in every Space and call.",
    personalUnreachable: "Couldn't reach the device that has this sound",
    personalRemoveDetail: "It leaves My sounds on all your devices.",
    personalSwitch: "Members can play their own sounds",
    personalSwitchHint: "Sounds from each member's My sounds play in this Space's voice channels. Turn off to allow only this Space's sounds and the default pack.",
    search: "Search sounds",
    clearSearch: "Clear search",
    noMatches: "No sounds match.",
    mute: "Mute soundboard",
    unmute: "Unmute soundboard",
    volume: "Soundboard volume",
    volumeValue: (percent: number) => `${percent}%`,
    manage: "Manage sounds",
    more: "More soundboard options",
    credits: "Sound credits",
    backToSounds: "Back to sounds",
    creditOriginal: "Original work, CC0",
    grid: "Sounds",
    play: (name: string) => `Play ${name}`,
    preview: (name: string) => `Preview ${name}`,
    stopPreview: (name: string) => `Stop the preview of ${name}`,
    favourite: (name: string) => `Add ${name} to favourites`,
    unfavourite: (name: string) => `Remove ${name} from favourites`,
    seconds: (value: string) => `${value} s`,
    comingSoon: "Coming soon",
    notDownloaded: "Not on this device yet. Press to download.",
    downloading: "Downloading",
    notEveryone: "Not available to everyone in this call",
    playing: "Playing",
    wait: (seconds: number) => `Wait ${seconds}s`,
    otherSpaceSound: "Sound from another Space",
    unknownSound: "a sound",
    someone: "Someone",
    emptySpace: "This Space has no sounds yet",
    emptyGroup: "This group has no sounds yet",
    emptyFavourites: "No favourites yet",
    emptyFavouritesHint: "Star a sound to keep it here.",
    loadFailed: "The pack could not be loaded",
    retry: "Try again",
    played: (name: string, sound: string) => `${name} played ${sound}`,
    youPlayed: (sound: string) => `You played ${sound}`,
    mutedChip: "Muted",
    unmuteAction: "Unmute",
    mutedToast: "Soundboard muted",
    unmutedToast: "Soundboard unmuted",
    peopleSounds: "Sounds by person",
    peerVolume: "Soundboard volume",
    peerMute: "Mute their sounds",
    peerUnmute: "Unmute their sounds",
    peerVolumeOf: (name: string) => `Sound volume for ${name}`,
    peerMuteOf: (name: string) => `Mute ${name}'s sounds`,
    peerUnmuteOf: (name: string) => `Unmute ${name}'s sounds`,
    count: (count: number, max: number) => `${count} of ${max} sounds`,
    add: "Add sound",
    packFull: "This Space's sound pack is full (48). Remove one to add another.",
    edit: (name: string) => `Edit ${name}`,
    remove: (name: string) => `Remove ${name}`,
    removeTitle: (name: string) => `Remove ${name}?`,
    removeDetail: "It leaves the sound pack for everyone and frees its slot.",
    removeConfirm: "Remove sound",
    removed: "Sound removed",
    addedBy: (name: string) => `Added by ${name}`,
    kilobytes: (value: string) => `${value} KB`,
    addTitle: "Add sound",
    editTitle: "Edit sound",
    chooseFile: "Choose a sound file",
    chooseOther: "Choose another file",
    trim: "Part to keep",
    trimStart: "Start",
    trimEnd: "End",
    selection: (seconds: string) => `${seconds} s selected`,
    name: "Name",
    namePlaceholder: "Name your sound",
    nameInvalid: "Use 1 to 32 characters.",
    emoji: "Emoji",
    emojiInvalid: "Use a single emoji.",
    previewUpload: "Preview",
    stopUpload: "Stop",
    save: "Save",
    reading: "Reading the file",
    decoding: "Checking the sound",
    saving: "Getting your sound ready",
    added: "Sound added",
    saved: "Sound saved",
    errorMessage: (code: string): string => commandErrorMessage("en", code),
    default: {
      airhorn: "Airhorn",
      rimshot: "Rimshot",
      sadTrombone: "Sad trombone",
      crickets: "Crickets",
      recordScratch: "Record scratch",
      applause: "Applause",
      bonk: "Bonk",
      bassDrop: "Bass drop",
      wow: "Wow",
      laughTrack: "Laugh track",
      ding: "Ding",
      failBuzzer: "Fail buzzer",
      drumroll: "Drumroll",
      crowdCheer: "Crowd cheer",
    },
  },
} as const;
