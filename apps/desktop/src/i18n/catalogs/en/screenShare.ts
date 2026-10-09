// Catalog for screen sharing (T13, `docs/design/screen-share.md`): the Share screen button and the
// live panel, the Go Live modal, the LIVE badge and Watch, the stream stage and its notices, every
// reason a watch or a share ended, the refusals of going live and watching, and Settings > Voice's
// "Help relay calls and streams". The questions asked before a move stops a stream keep the calls catalog
// (`calls.askStopStreamAndMove`): they belong to the one-call rules.

import type { ShareEndedReason } from "../../../features/screenShare/shareController";
import type { WatchEndedReason } from "../../../features/screenShare/watchController";
import type { ShareNotice, ViewerNotice } from "../../../bridge/screenShareBridge";

export const screenShareMessages = {
  // The Share screen button and the live section of the voice panel.
  shareScreen: "Share screen",
  shareScreenHint: "Show your screen or a window to everyone in this call",
  panelLabel: "Screen sharing",
  liveNow: "You're live",
  qualitySummary: (resolution: string, frameRate: number) => `${resolution} · ${frameRate} fps`,
  stop: "Stop",
  stopLabel: "Stop sharing your screen",
  changeSource: "Change source",
  changeSourceLabel: "Choose another screen or window to share",
  quality: "Quality",
  qualityLabel: "Stream quality",
  qualityHint: "The stream keeps running while you change it; viewers get a fresh picture.",
  previewLabel: "Preview of what you share",
  watchingShort: (count: number) => `${count} watching`,
  watchingCount: (count: number) =>
    count === 0
      ? "Nobody is watching yet"
      : count === 1
        ? "1 person is watching"
        : `${count} people are watching`,
  viewersLabel: "Who is watching",
  viewersTitle: "Watching your screen",
  viewersEmpty: "Nobody yet. People in this call see a Watch button next to your name.",
  viewersClose: "Close the list of viewers",

  // The Go Live modal.
  goLiveTitle: "Go live",
  goLiveIn: (place: string) => `Share your screen with everyone in ${place}.`,
  goLiveWith: (name: string) => `Share your screen with ${name}.`,
  goLiveHere: "Share your screen with everyone in this call.",
  whatToShare: "What to share",
  screen: "Screen",
  screenDescription: "Everything on one of your displays",
  window: "Window",
  windowDescription: "Just one app's window",
  resolution: "Resolution",
  resolutionName: (resolution: "p720" | "p1080" | "p1440" | "source") => {
    switch (resolution) {
      case "p720":
        return "720p";
      case "p1080":
        return "1080p";
      case "p1440":
        return "1440p";
      case "source":
        return "Source";
    }
  },
  frameRate: "Frame rate",
  frameRateName: (frameRate: number) => `${frameRate} fps`,
  directViewers: (count: number) =>
    count === 1
      ? "Your connection feeds 1 viewer directly at this quality."
      : `Your connection feeds about ${count} viewers directly at this quality.`,
  directViewersMore: "Everyone past that watches through other viewers.",
  directViewersNone:
    "Your connection can't feed a viewer directly at this quality. Choose a lower one.",
  privacyMode: "Privacy mode: fewer direct viewers",
  privacyModeHint:
    "Privacy mode sends everything through relays, so only 720p and 1080p at up to 30 fps are offered.",
  onlyThisCall: "Only people in this call can watch.",
  pickerNext: (surface: "monitor" | "window") =>
    surface === "window"
      ? "Next, your system asks which window to share."
      : "Next, your system asks which screen to share.",
  includeSound: "Include sound",
  includeSoundHint: "Everything your computer plays, except Yappers's own sounds and voices",
  soundLabel: "Share the sound your computer plays",
  goLive: "Go live",
  goLiveWorking: "Waiting for your choice…",
  noQualityOffered: "This device can't encode video for sharing.",
  loadingSettings: "Checking what this device can share…",

  // Going live, changing the source or the quality: what went wrong.
  startFailure: (reason: "unsupported" | "capture_failed" | "backend", code: string): string => {
    if (reason === "unsupported") {
      return "This device can't share at this quality. Choose a lower one.";
    }
    if (reason === "capture_failed") {
      return "Your screen couldn't be captured. Check that Yappers may record your screen in your system's privacy settings.";
    }
    switch (code) {
      case "screen_share_not_in_call":
        return "Join the call first, then go live.";
      case "screen_share_no_speak_standing":
        return "You can't stream in this channel.";
      case "screen_share_already_live":
        return "You're already sharing your screen.";
      case "screen_share_sound_unavailable":
        return "Your computer's sound couldn't be captured. Go live without sound, or try again.";
      case "screen_share_capture_unavailable":
        return "Screen sharing needs macOS 14 or later.";
      case "app_locked":
        return "Yappers is locked. Unlock it first.";
      default:
        return "Going live didn't work. Try again.";
    }
  },
  changeSourceFailed: "The new source couldn't be shared. Your stream goes on with the old one.",
  // macOS refused the capture (SS8).
  captureDenied: "Allow Yappers in System Settings > Privacy > Screen Recording.",
  openSettings: "Open Settings",
  soundBlocked: "No sound reaches your viewers. Allow Yappers to record system audio in System Settings.",
  qualityFailed: "That quality isn't available while you're live.",
  soundFailed: "The sound couldn't be changed. Your stream goes on as it was.",

  // The sharer is told why a stream stopped (a stop by the person, or leaving the call, is not news).
  shareEnded: (reason: Exclude<ShareEndedReason, "stopped" | "call_left">): string => {
    switch (reason) {
      case "listen_standing":
        return "You can't stream in this channel.";
      case "app_locked":
        return "Your screen share was stopped by the app lock.";
      case "source_closed":
        return "The shared window was closed, so your stream stopped.";
      case "encoder_failed":
        return "Your stream stopped because this device's video encoder failed.";
      case "capture_failed":
        return "Screen capture stopped, so your stream ended.";
    }
  },
  shareNotice: (notice: ShareNotice): string => {
    switch (notice) {
      case "slow_upload":
        return "Your connection is slow: quality lowered";
      case "relay_budget":
        return "Relayed viewers are limited: quality lowered";
    }
  },

  // The LIVE badge and Watch.
  liveBadge: "Live",
  liveBadgeLabel: (name: string) => `${name} is live`,
  youAreLive: "You're live",
  watch: "Watch",
  watchLabel: (name: string) => `Watch ${name}'s screen`,
  watchHint: "Watch this stream",
  isSharing: (name: string) => `${name} is sharing their screen`,
  watchingNow: (name: string) => `Watching ${name}`,
  stopWatching: "Stop watching",
  stopWatchingLabel: (name: string) => `Stop watching ${name}'s screen`,
  openStage: "Open the stream",
  blockedNoWatch: "You blocked them, so their stream isn't shown.",

  // The stream stage.
  stageLabel: (name: string) => `${name}'s screen`,
  stageMeta: (width: number, height: number, frameRate: number) =>
    `${width} × ${height} · ${frameRate} fps`,
  viewportLabel: (name: string) => `The shared screen of ${name}`,
  connecting: "Connecting to the stream…",
  fullScreen: "Full screen",
  exitFullScreen: "Exit full screen",
  streamVolume: "Stream volume",
  streamVolumeValue: (percent: number) => `${percent} %`,
  muteStream: "Mute the stream",
  unmuteStream: "Unmute the stream",
  streamVolumeFailed: "The stream volume couldn't be saved.",
  fullScreenHint: "Double-click or press Esc to leave full screen",
  stripLabel: "In this call",
  dismissEnded: "Close",
  viewerNotice: (notice: ViewerNotice): string => {
    switch (notice) {
      case "reconnecting":
        return "Reconnecting to the stream…";
      case "catching_up":
        return "Poor connection: catching up";
    }
  },
  watchEnded: (reason: WatchEndedReason): string => {
    switch (reason) {
      case "stream_ended":
      case "not_live":
        return "The stream ended";
      case "full":
        return "This stream is full. Try again in a moment.";
      case "unsupported_codec":
        return "This device can't play this stream";
      case "unavailable":
        return "This stream isn't available to you right now";
      case "link_lost":
        return "The connection to the stream was lost";
      case "blocked":
        return "You blocked this person, so you can't watch their stream";
      case "decode_failed":
        return "This device stopped decoding the stream. Try watching again.";
      case "app_locked":
        return "Watching was stopped by the app lock";
    }
  },
  watchFailure: (code: string): string => {
    switch (code) {
      case "screen_share_not_in_call":
        return "Join the call first, then watch.";
      case "screen_share_sharer_unreachable":
        return "Couldn't reach them for the stream. Try again in a moment.";
      case "screen_share_blocked":
        return "You blocked this person, so you can't watch their stream.";
      case "screen_share_own_stream":
        return "That's your own stream.";
      case "screen_share_already_watching":
        return "You're already watching a stream.";
      case "app_locked":
        return "Yappers is locked. Unlock it first.";
      default:
        return "The stream couldn't be opened. Try again.";
    }
  },
  streamEndedBeforeWatch: "The stream ended before you could watch",

  // Settings > Voice.
  helpRelay: "Help relay calls and streams",
  helpRelayHint:
    "When your connection can spare it, pass calls and streams on to others. Turn this off to only receive. In privacy mode this device never relays.",
  helpRelayFailed: "That setting couldn't be saved.",
} as const;
