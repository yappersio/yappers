// The scenario catalogue of screen sharing (`features/screenShare/`, T13, SS5 and SS6): the LIVE
// badge in the channel list, the stage with a sharer's Watch button and the stream itself, the Go
// Live modal, this device's own live panel, privacy mode's limits, a device that cannot share, and
// a friend's share in a DM call. Each id names the world (`fixtures/screen-share.mjs`) that starts
// with the scripted streamers; the steps click through the same controls a person does, addressed
// by catalog key so they run in either language.

import { accountId, channelId, spaceId } from "../ids.mjs";

const TOKYO_GENERAL_ROUTE = `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`;
const TOKYO_LOUNGE_ROUTE = `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "lounge")}`;
const AIKO_ROUTE = `/messages/classic/${accountId("aiko")}`;

const click = (nameKey) => ({ kind: "click", role: "button", nameKey });
/** The panel's Share screen button opens the Go Live modal. */
const OPEN_GO_LIVE = [click("screenShare.shareScreen")];
/** The Window card, whose one-line tip names the covered-or-minimized slowdown. */
const PICK_WINDOW = { kind: "click", role: "radio", nameKey: "screenShare.window" };
/** The Video device card: a camera or a virtual one streamed as the screen. */
const PICK_VIDEO_DEVICE = { kind: "click", role: "radio", nameKey: "screenShare.videoDevice" };
/** Go live once the modal has read the host; a moment for the fake picker, encoder and viewers. */
const GO_LIVE = [
  ...OPEN_GO_LIVE,
  { kind: "wait", ms: 900 },
  click("screenShare.goLive"),
  { kind: "wait", ms: 4_000 },
];
/** Watch Aiko's stream from her card's LIVE badge, and a moment for the first picture. */
const WATCH = [
  { kind: "click-target", selector: 'button.hub-scope-live-badge[data-mode="watch"]' },
  { kind: "wait", ms: 2_500 },
];

export const SCREEN_SHARE_SCENARIOS = [
  { id: "screen-share-channel-list", world: "screen-share-away", route: TOKYO_GENERAL_ROUTE },
  { id: "screen-share-stage", world: "screen-share-voice", route: TOKYO_LOUNGE_ROUTE },
  {
    id: "screen-share-watching",
    world: "screen-share-voice",
    route: TOKYO_LOUNGE_ROUTE,
    steps: WATCH,
  },
  {
    id: "screen-share-go-live",
    world: "screen-share-voice",
    route: TOKYO_LOUNGE_ROUTE,
    steps: OPEN_GO_LIVE,
  },
  {
    id: "screen-share-go-live-window",
    world: "screen-share-voice",
    route: TOKYO_LOUNGE_ROUTE,
    steps: [
      ...OPEN_GO_LIVE,
      PICK_WINDOW,
      { kind: "wait", ms: 200 },
      {
        kind: "hover-target",
        selector:
          '[data-scope="go-live"][data-part="window-tip"] button[data-scope="info-tip"][data-part="trigger"]',
      },
    ],
  },
  // The app's own picker on Windows (native capture, 2026-11-21): the screens, then the windows.
  {
    id: "screen-share-native-picker",
    world: "screen-share-native-picker",
    route: TOKYO_LOUNGE_ROUTE,
    steps: [...OPEN_GO_LIVE, { kind: "wait", ms: 1_200 }],
  },
  {
    id: "screen-share-native-picker-window",
    world: "screen-share-native-picker",
    route: TOKYO_LOUNGE_ROUTE,
    steps: [
      ...OPEN_GO_LIVE,
      { kind: "wait", ms: 900 },
      PICK_WINDOW,
      { kind: "wait", ms: 900 },
      { kind: "click-target", selector: '[data-scope="native-sources"] label:has(input[value="w:101"])' },
      { kind: "wait", ms: 200 },
    ],
  },
  // Settings > Voice on Windows: the switch back to the page's capture.
  {
    id: "screen-share-native-settings",
    world: "screen-share-native-picker",
    route: "/settings/voice",
    steps: [{ kind: "wait", ms: 900 }],
  },
  {
    id: "screen-share-live",
    world: "screen-share-voice",
    route: TOKYO_LOUNGE_ROUTE,
    steps: GO_LIVE,
  },
  {
    id: "screen-share-privacy",
    world: "screen-share-privacy",
    route: TOKYO_LOUNGE_ROUTE,
    steps: OPEN_GO_LIVE,
  },
  { id: "screen-share-unsupported", world: "screen-share-unsupported", route: TOKYO_LOUNGE_ROUTE },
  // A video device as the source (OBS Virtual Camera, 2026-11-20): the third card and its list.
  {
    id: "video-source-go-live",
    world: "screen-share-voice",
    route: TOKYO_LOUNGE_ROUTE,
    steps: [
      ...OPEN_GO_LIVE,
      { kind: "wait", ms: 900 },
      PICK_VIDEO_DEVICE,
      { kind: "wait", ms: 300 },
      { kind: "click", role: "combobox", nameKey: "screenShare.deviceLabel" },
      { kind: "wait", ms: 300 },
    ],
  },
  // The camera a call sends, under the audio devices in Settings > Voice, its list open.
  {
    id: "video-source-settings",
    world: "screen-share-voice",
    route: "/settings/voice",
    steps: [
      { kind: "wait", ms: 900 },
      { kind: "click", role: "combobox", nameKey: "voice.cameraDevice" },
      { kind: "wait", ms: 300 },
    ],
  },
  { id: "screen-share-dm", world: "screen-share-dm", route: AIKO_ROUTE },
  { id: "screen-share-dm-watching", world: "screen-share-dm", route: AIKO_ROUTE, steps: WATCH },
  // Locking by hand while live asks first (issue #133): the lock ends the stream, the call goes on.
  {
    id: "lock-live-confirm",
    world: "screen-share-voice",
    route: TOKYO_LOUNGE_ROUTE,
    params: { lock: "set" },
    steps: [...GO_LIVE, click("lock.lockNow"), { kind: "wait", ms: 600 }],
  },
];
