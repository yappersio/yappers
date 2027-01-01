import { commandErrorMessage } from "../../commandErrors";
// Catalog for screen sharing (T13, `docs/design/screen-share.md`): the Share screen button and the
// live panel, the Go Live modal, the LIVE badge and Watch, the stream stage and its notices, every
// reason a watch or a share ended, the refusals of going live and watching, and Settings > Voice's
// "Help relay calls and streams". The questions asked before a move stops a stream keep the calls catalog
// (`calls.askStopStreamAndMove`): they belong to the one-call rules.

import type { ShareEndedReason } from "../../../features/screenShare/shareController";
import type { MediaEndedReason } from "../../../features/screenShare/watchController";
import type { ShareNotice, ViewerNotice } from "../../../bridge/screenShareBridge";

export const screenShareMessages = {
  // The Share screen button and the live section of the voice panel.
  shareScreen: "Share screen",
  panelLabel: "Screen sharing",
  qualitySummary: (resolution: string, frameRate: number) => `${resolution} · ${frameRate} fps`,
  stop: "Stop",
  stopLabel: "Stop sharing your screen",
  changeSource: "Change source",
  changeSourceLabel: "Choose another screen or window to share",
  // The app's own source picker (Windows).
  chooseScreen: "Choose a screen",
  chooseWindow: "Choose a window",
  noScreens: "No screen to share was found.",
  noWindows: "No window to share. Open the app you want to share first.",
  screenNumber: (number: number) => `Screen ${number}`,
  sourceMinimized: "Restore this window to share it",
  shareBusy: "You are already sharing your screen.",
  sourceSize: (width: number, height: number) => `${width}×${height}`,
  shareThis: "Share",
  qualityLabel: "Stream quality",
  qualityHint: "Changes apply live; the stream keeps running.",
  previewLabel: "Preview of what you share",
  sharing: "Sharing",
  showShareDetails: "Show share details",
  hideShareDetails: "Hide share details",
  watchingShort: (count: number) => `${count} watching`,
  watchingCount: (count: number) =>
    count === 0
      ? "Nobody is watching yet"
      : count === 1
        ? "1 person is watching"
        : `${count} people are watching`,
  viewersLabel: "Who is watching",
  viewersTitle: "Watching your screen",
  viewersEmpty: "Nobody yet. Others in the call can tap Watch.",
  viewersClose: "Close the list of viewers",
  watchingInCall: "Watching in the call",
  stats: "Stats",
  statsClose: "Close the stats",
  statsEmpty: "No numbers yet; they arrive every 10 seconds.",
  statsUnknown: "–",
  statsEncoding: (encoding: number) => (encoding === 0 ? "Main" : "Low"),
  statsCapture: (fps: number, delivered: string, asked: string) =>
    `Capture ${fps} fps · ${delivered} (asked ${asked})`,
  statsEncode: (fps: number, repeated: number, ms: string) =>
    `Encode ${fps} fps (${repeated} repeated) · ${ms} ms`,
  statsSent: (fps: number) => `Sent ${fps} fps`,
  nativeCapture: "Built-in screen capture",
  nativeCaptureHint:
    "Shares windows and games smoothly. Turn it off if sharing your screen fails on this computer.",
  nativeCaptureFailed: "The setting couldn't be changed. Try again.",
  statsPathPage: "Capture: in the app's page",
  statsPathNative: (way: "monitor" | "crop" | "window", encoder: "hardware" | "software") =>
    `Capture: built-in, ${
      way === "monitor" ? "whole screen" : way === "crop" ? "window cut from its screen" : "window"
    } · ${encoder === "hardware" ? "GPU" : "software"} encoder`,
  statsBitrate: (mbit: string, bpp: string) => `Bitrate ${mbit} Mbit/s · ${bpp} bpp`,
  statsKeyframes: (count: number) => `Keyframes ${count}`,
  statsDropped: (total: number, encoder: number, pipeline: number, host: number) =>
    `Dropped ${total} (encoder ${encoder}, pipeline ${pipeline}, host ${host})`,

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
  screenOrWindow: "Screen or window",
  screenOrWindowDescription: "Your system asks which one next",
  windowTipLead: "Sharing a window",
  windowTipLabel: "Sharing a window",
  windowTip:
    "A window that is covered or minimized may update slowly. Keep it visible, or share your whole screen.",
  videoDevice: "Video device",
  videoDeviceDescription: "What a camera or OBS sends",
  videoDeviceTipLead: "Device to stream",
  videoDeviceTipLabel: "About video devices",
  videoDeviceTip: "A camera or a virtual camera, e.g. OBS Virtual Camera.",
  deviceLabel: "Device",
  deviceUnnamed: (place: number) => `Camera ${place}`,
  noVideoDevice: "No video device found",
  resolution: "Resolution",
  resolutionName: (resolution: "p360" | "p720" | "p1080" | "p1440" | "source") => {
    switch (resolution) {
      case "p360":
        return "360p";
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
  bestFor: "Best for",
  smoothMotion: "Smooth motion",
  sharpText: "Sharp text",
  directViewers: (count: number) =>
    count === 1
      ? "Your connection feeds 1 viewer directly at this quality."
      : `Your connection feeds about ${count} viewers directly at this quality.`,
  directViewersMore: "Everyone past that watches through other viewers.",
  directViewersNone:
    "Your connection can't stream at this quality. Choose a lower one.",
  privacyMode: "Privacy mode: fewer viewers",
  privacyModeHint:
    "Relays only, so up to 1080p at 30 fps.",
  onlyThisCall: "Only people in this call can watch.",
  pickerNextDevice: "The stream starts with the device you chose.",
  pickerNextSystem: "Next, your system asks which screen or window to share.",
  pickerNextScreen: "Next, your system asks which screen to share.",
  pickerNextWindow: "Next, your system asks which window to share.",
  includeSound: "Include sound",
  includeSoundHint: "All computer audio except Yappers",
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
      return "Couldn't capture your screen. Allow screen recording for Yappers in system settings.";
    }
    return commandErrorMessage("en", code, "screenShare.startFailure");
  },
  changeSourceFailed: "The new source couldn't be shared. Your stream goes on with the old one.",
  // macOS refused the capture (SS8).
  captureDenied: "Allow Yappers in System Settings > Privacy > Screen Recording.",
  deviceDenied: "Allow camera access for Yappers in your system settings.",
  deviceFailed: "Couldn't open this video device. Close other apps using it, or choose another.",
  openSettings: "Open Settings",
  soundBlocked: "Viewers get no sound. Allow system audio recording in System Settings.",
  qualityFailed: "That quality isn't available while you're live.",
  soundFailed: "The sound couldn't be changed. Your stream goes on as it was.",

  // The sharer is told why a stream stopped (a stop by the person, or leaving the call, is not news).
  shareEnded: (reason: Exclude<ShareEndedReason, "stopped" | "call_left">): string => commandErrorMessage("en", "screen_share_ended_" + reason, "screenShare.shareEnded"),
  shareNotice: (notice: ShareNotice): string => {
    switch (notice) {
      case "capture_limited":
        return "Capture or encoding is struggling on this device.";
      case "viewer_skips":
        return "A viewer reported skipped frames. Quality reduced.";
      case "path_pressure":
        return "The video path is congested. Quality reduced.";
      case "relay_pressure":
        return "The relay path is congested. Quality reduced.";
      case "relay_budget":
        return "Relay limit: quality lowered";
    }
  },

  // The LIVE badge and Watch.
  liveBadge: "Live",
  liveBadgeLabel: (name: string) => `${name} is live`,
  youAreSharing: "You're sharing",
  startedSharing: (name: string) => `${name} started sharing their screen`,
  watch: "Watch",
  watchLabel: (name: string) => `Watch ${name}'s screen`,
  watchingNow: (name: string) => `Watching ${name}`,
  stopWatching: "Stop watching",
  stopWatchingLabel: (name: string) => `Stop watching ${name}'s screen`,
  openStage: "Open the stream",

  // The stream stage.
  stageMeta: (width: number, height: number, frameRate: number) =>
    `${width} × ${height} · ${frameRate} fps`,
  connecting: "Connecting to the stream…",
  fullScreen: "Full screen",
  exitFullScreen: "Exit full screen",
  streamVolume: "Stream volume",
  streamVolumeValue: (percent: number) => `${percent} %`,
  muteStream: "Mute the stream",
  unmuteStream: "Unmute the stream",
  streamVolumeFailed: "The stream volume couldn't be saved.",
  dismissEnded: "Close",
  viewerNotice: (notice: ViewerNotice): string => {
    switch (notice) {
      case "reconnecting":
        return "Reconnecting to the stream…";
      case "catching_up":
        return "Poor connection: catching up";
    }
  },
  watchEnded: (reason: MediaEndedReason): string => commandErrorMessage("en", "screen_watch_" + reason, "screenShare.watchEnded"),
  watchFailure: (code: string): string => commandErrorMessage("en", code, "screenShare.watchFailure"),
  streamEndedBeforeWatch: "The stream ended before you could watch",

  // A DM call's camera.
  camera: "Camera",
  cameraOn: "Turn camera on",
  cameraOff: "Turn camera off",
  flipCamera: "Flip camera",
  selfCameraLabel: "Your camera",
  cameraDenied: "Camera access denied",
  cameraFailed: "The camera couldn't start",
  cameraNotAllowed: "You can't turn on a camera here",
  cameraBackground: "Camera turned off in the background",
  cameraFallback: "Your chosen camera isn't connected. Using the default camera.",

  // Settings > Voice.
  helpRelay: "Help relay calls and streams",
  helpRelayHint:
    "Passes calls and streams on when you have spare bandwidth. Off in privacy mode.",
  helpRelayFailed: "That setting couldn't be saved.",
  // Drawing on a shared screen.
  draw: "Draw",
  drawAsked: "Asked…",
  drawPenOn: "Stop drawing",
  drawPenOff: "Draw again",
  drawRequest: (name: string) => `${name} wants to draw on your screen`,
  drawAllow: "Allow",
  drawDecline: "Decline",
  drawDeclined: "Your request to draw was declined",
  drawExpired: "Nobody answered your request to draw",
  drawRevoked: "You can no longer draw on this screen",
  drawStop: (name: string) => `Stop ${name} drawing`,
  drawLayer: "Drawing on the shared screen",
  // Who may draw on or control this device's shared screen.
  permissionsTitle: "Allowed on your screen",
  permissionDraw: "Can draw",
  permissionControl: "Can control",
  permissionStop: "Stop",

  // Remote control during a screen share.
  controlRequest: "Request control",
  controlAsked: "Asked…",
  controlStop: "Stop control",
  controlStopNamed: (name: string) => `Stop ${name} controlling`,
  controlDeclined: "Your request to control was declined",
  controlExpired: "Nobody answered your request to control",
  controlRevoked: "You can no longer control this screen",
  controlActive: (name: string) => `${name} is controlling`,
  controlYou: "You are controlling",
  controlLayer: "Controlling the shared screen. Press Escape twice to stop.",
  controlKeyboard: "Keyboard",
  controlGlow: "Show a glow while someone controls",
  controlGlowHint:
    "A soft border marks the controlled screen. The Stop pill stays either way.",
  controlRequestTitle: (name: string) =>
    `${name} wants to control your mouse and keyboard.`,
  controlRequestBody:
    "They will have full access to your desktop on the shared screen and can open any app or setting there, even with system shortcuts off.",
  controlAllowShortcuts: "Allow system shortcuts",
  controlAllowShortcutsHint:
    "Windows, Alt+Tab and similar system shortcuts. Off by default.",
  controlContact: "In your contacts",
  controlNotContact: "Not in your contacts",
  controlAccountCode: (code: string) => `Account code ${code}`,
  controlUnverified: "Remote control isn't available on this platform yet.",
  controlElevated: "Yappers is running as administrator. Restart it normally to allow control.",
  controlCtrlAltDel: "Ctrl+Alt+Del can't be sent.",
  controlAllow: "Allow",
  controlDecline: "Decline",
  controlAccessibility:
    "Allow Yappers in Privacy & Security → Accessibility, then ask again.",
  controlWayland: "Control isn't supported on Wayland yet.",
  controlFailed: "That control request couldn't be answered.",
  controlBlocked: (reason: "elevated" | "app_window"): string => reason === "elevated"
    ? "An administrator window can't be controlled"
    : "Yappers' own windows can't be controlled. Move them aside or switch to another window.",
  controlEnded: (reason:
    | "released"
    | "revoked"
    | "controller_left"
    | "idle"
    | "flood"
    | "app_locked"
    | "chat_locked"
    | "screen_locked"
    | "share_ended"
    | "replaced"
    | "hotkey"
    | "hook_lost"): string => {
    switch (reason) {
      case "released": return "Control ended";
      case "revoked": return "Control stopped";
      case "controller_left": return "The controller left";
      case "idle": return "Control ended after 10 minutes without input";
      case "flood": return "Control ended: too much input";
      case "app_locked": return "Control ended: the app was locked";
      case "chat_locked": return "Control ended: a chat lock engaged";
      case "screen_locked": return "Control ended: the screen was locked";
      case "share_ended": return "Control ended with the stream";
      case "replaced": return "Another person took control";
      case "hook_lost": return "Control ended: the input hooks stopped responding";
      case "hotkey": return "Control ended with the emergency hotkey";
    }
  },
} as const;
