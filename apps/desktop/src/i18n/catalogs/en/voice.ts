// Catalog for Space voice (plan slice V9): voice channels and their
// participants in the channel sidebar, the voice panel, the device and
// push-to-talk controls shared by the panel's popover and the settings
// page's voice section, and the media-error notices with what to do about
// each. Command refusals keep `scopedSpaces.errorMessage`, which covers
// `scoped_audio_unavailable` with the other closed scoped codes. Plan slice
// V9b adds the sidebar's per-channel settings gear's accessible name.

import type { ScopedVoiceMediaError } from "../../../bridge/scopedVoiceBridge";

export const voiceMessages = {
  // Channel sidebar.
  joinChannel: (name: string) => `Join voice channel ${name}`,
  connectedChannel: (name: string) => `Voice channel ${name}, connected`,
  joiningChannel: (name: string) => `Joining voice channel ${name}…`,
  participantsLabel: (name: string) => `In ${name}`,
  channelSettingsFor: (name: string) => `Channel settings for ${name}`,
  you: "You",
  speaking: "Speaking",
  muted: "Muted",
  deafened: "Deafened",
  linkConnecting: "Connecting…",
  linkReconnecting: "Reconnecting…",
  linkRelayed: (name: string) =>
    `Connected to ${name} through a relay, not directly; audio may lag.`,
  voiceChannelPrompt: "This is a voice channel. Join it from the channel list.",

  // Voice panel.
  panelLabel: "Voice",
  connected: "Voice connected",
  joining: "Connecting…",
  connectedNoAudio: "Connected without audio",
  channelInSpace: (channel: string, space: string) => `${channel} / ${space}`,
  mute: "Mute",
  deafen: "Deafen",
  leave: "Disconnect",
  settings: "Voice settings",
  pushToTalkHint: (key: string) => `Push to talk: hold ${key}`,
  transmitting: "Transmitting",
  retryMedia: "Try again",
  mediaError: (code: ScopedVoiceMediaError): string => {
    switch (code) {
      case "unsupported":
        return "Voice isn't supported on this device yet.";
      case "device_unavailable":
        return "Your microphone or speaker isn't available. Choose another device.";
      case "permission_denied":
        return "Hub isn't allowed to use your microphone. Allow microphone access in your system's privacy settings, then try again.";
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

  // Devices and push-to-talk (panel popover and settings section).
  inputDevice: "Input device",
  outputDevice: "Output device",
  systemDefault: "System default",
  defaultDevice: (name: string) => `${name} (default)`,
  unnamedDevice: "Unnamed device",
  devicesLoading: "Loading audio devices…",
  inputMode: "Input mode",
  voiceActivity: "Voice activity",
  pushToTalk: "Push to talk",
  pushToTalkKey: "Push-to-talk key",
  recordingKey: "Press a key… (Esc cancels)",
  recordKeyLabel: (key: string) => `Push-to-talk key: ${key}. Change key`,
  globalShortcut: "Also while Hub isn't focused",
  globalShortcutHint: "Other apps don't receive this key while it's in use.",
  globalShortcutActive: "Works in every app while you're in a voice channel.",
  globalShortcutFailed: (key: string) =>
    `${key} couldn't be registered for every app; push to talk works only while Hub is focused. Choose another key to try again.`,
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
} as const;
