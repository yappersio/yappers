// P5's scenario catalogue (hub-rebuild-plan.md 6.3), for the Discord-like
// voice stage (`features/scopedSpaces/ScopedVoiceStage.tsx` and friends), and
// M6's call stage (`features/calls/CallSurface.tsx`): one tile grid, every
// tile state, focus, paging, the Space Watch card and the Canvas panel.

import { channelId, spaceId } from "../ids.mjs";

const TOKYO_LOUNGE_ROUTE = `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "lounge")}`;

/** The live camera pictures in the call stage. */
const LIVE_CAMERA = '.call-surface .call-tile[data-kind="camera"][data-state="live"]';
const FOCUS_SCREEN = '.call-surface[data-focus] .call-focus .call-tile[data-kind="screen"]';
const FOCUS_CAMERA = '.call-surface[data-focus] .call-focus .call-tile[data-kind="camera"]';
const WATCH_CARD = '.call-tile[data-state="screen-not-watched"] [data-call-part="watch"]';
const OWN_CAMERA = '.call-surface .call-tile[data-state="own-camera"] .hub-camera-self';

export const VOICE_SCENARIOS = [
  ...[false, true].map(group => ({ id: group ? "call-media-group-mixed" : "call-media-mixed",
    world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
      { kind: "seed-call-media", cameras: 1, roster: 4, group },
      { kind: "assert-call-media", cameras: 1 }, { kind: "assert-call-roster", count: 5 },
    ] })),
  ...["collapsed", "away"].map(state => ({ id: `call-media-ptt-${state}`,
    world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
      { kind: "seed-call-media", cameras: 1, roster: 4, ptt: true },
      { kind: "assert-call-media", cameras: 1 },
      state === "away" ? { kind: "navigate", route: "/people" } :
        { kind: "click-target", selector: ".call-strip-summary" },
      { kind: "assert-call-media", cameras: 0, collapsed: true },
      { kind: "assert-call-roster", count: 0 },
    ] })),
  { id: "call-media-ptt", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 1, roster: 4, ptt: true },
    { kind: "assert-call-media", cameras: 1 }, { kind: "assert-call-roster", count: 5 },
  ] },
  { id: "call-media-roster", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 5, roster: 25 },
    { kind: "assert-call-media", cameras: 5 },
    { kind: "assert-call-roster", count: 26 },
  ] },
  // M6: the grid at every size the brief asks for, and the second page of a 17-camera call.
  ...[[2, 1], [4, 3], [9, 8], [16, 15]].map(([people, cameras]) => ({
    id: `call-media-grid-${people}`, world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
      { kind: "seed-call-media", cameras, roster: people - 1 },
      { kind: "assert-call-roster", count: people },
      { kind: "assert-call-media", cameras },
      { kind: "wait-for", selector: LIVE_CAMERA },
    ] })),
  { id: "call-media-grid-17", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 17, roster: 17 },
    { kind: "assert-call-roster", count: 18 },
    { kind: "assert-call-media", cameras: 17 },
    { kind: "wait-for", selector: LIVE_CAMERA },
    { kind: "click-target", selector: ".call-media-pager button:last-of-type" },
    { kind: "wait", ms: 800 },
  ] },
  { id: "call-media-paged", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 17 }, { kind: "assert-call-media", cameras: 17 },
    { kind: "click-target", selector: ".call-media-pager button:last-of-type" },
    { kind: "wait", ms: 800 },
  ] },
  ...["collapsed", "away"].map(state => ({ id: `call-media-group-${state}`, world: "default", route: "/messages", steps: [
    { kind: "seed-call-media", cameras: 3, group: true }, { kind: "assert-call-media", cameras: 3 },
    state === "away" ? { kind: "navigate", route: "/people" } :
      { kind: "click-target", selector: ".call-strip-summary" },
    { kind: "assert-call-media", cameras: 0, collapsed: true },
  ] })),
  // A two-person group call is the phone's one-to-one layout (the DM stage shares the same
  // components and is covered by the dm-call scenarios and the call-media unit tests).
  { id: "call-media-1to1", world: "default", route: "/messages", steps: [
    { kind: "seed-call-media", cameras: 1, roster: 1, group: true },
    { kind: "assert-call-media", cameras: 1 },
  ] },
  { id: "call-media-space-consent", world: "default", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 3, joined: false },
    { kind: "wait-for", selector: ".call-join-actions" },
  ] },

  ...[1, 3, 5].map(cameras => ({ id: `call-media-space-${cameras}`, world: "voice-connected",
    route: TOKYO_LOUNGE_ROUTE, steps: [{ kind: "seed-call-media", cameras },
      { kind: "assert-call-media", cameras }] })),
  { id: "call-media-collapsed", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 3 },
    { kind: "wait-for", selector: LIVE_CAMERA },
    { kind: "click-target", selector: "[data-call-strip][data-expanded=true] .call-strip-summary" },
    { kind: "assert-call-media", cameras: 0, collapsed: true },
  ] },
  { id: "call-media-away", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 3 },
    { kind: "wait-for", selector: LIVE_CAMERA },
    { kind: "navigate", route: "/people" },
    { kind: "assert-call-media", cameras: 0, collapsed: true },
  ] },
  { id: "call-media-group", world: "default", route: "/messages", steps: [
    { kind: "seed-call-media", cameras: 3, group: true },
    { kind: "wait-for", selector: LIVE_CAMERA },
  ] },
  { id: "call-media-consent", world: "default", route: "/messages", steps: [
    { kind: "seed-call-media", cameras: 3, group: true, joined: false },
    { kind: "wait-for", selector: ".group-incoming-call" },
  ] },

  // Every state of the design's table: off, connecting, live, paused by the sender's budget,
  // reconnecting, cannot play, plus this device's own camera and screen.
  { id: "call-media-tile-states", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 6, roster: 7,
      states: ["live", "connecting", "paused", "reconnecting", "cannot-play", "full"] },
    { kind: "wait", ms: 900 },
    { kind: "wait-for", selector: '.call-tile[data-state="paused"]' },
    { kind: "wait-for", selector: '.call-tile[data-state="cannot-play"]' },
  ] },
  { id: "call-media-own-camera", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 1, roster: 2 }, { kind: "assert-call-media", cameras: 1 },
    { kind: "click", role: "button", nameKey: "screenShare.cameraOn" },
    { kind: "wait-for", selector: OWN_CAMERA }, { kind: "wait", ms: 600 },
  ] },
  // The Space Watch card: a screen waits for an explicit Watch, then focuses with the cameras in
  // the strip (acceptance: a watched screen never replaces the cameras).
  { id: "call-media-watch-card", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 3, roster: 5, screen: true },
    { kind: "wait-for", selector: WATCH_CARD },
  ] },
  { id: "call-media-screen-focus", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 3, roster: 5, screen: true },
    { kind: "wait-for", selector: WATCH_CARD },
    { kind: "click-target", selector: WATCH_CARD },
    { kind: "wait-for", selector: FOCUS_SCREEN },
    { kind: "wait-for", selector: LIVE_CAMERA },
  ] },
  { id: "call-media-focus-pin", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 2, roster: 3 }, { kind: "assert-call-media", cameras: 2 },
    { kind: "wait-for", selector: LIVE_CAMERA },
    { kind: "click-target", selector: `${LIVE_CAMERA} [data-call-part="pin"]` },
    { kind: "wait-for", selector: FOCUS_CAMERA },
  ] },
  // The owner's acceptance shot: a 5-person call with 3 cameras and 1 screen, unfocused, focused
  // and mid-transition (the 250 ms FLIP).
  { id: "call-media-five-unfocused", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 3, roster: 5, screen: true },
    { kind: "wait-for", selector: WATCH_CARD },
    { kind: "click-target", selector: WATCH_CARD },
    { kind: "wait-for", selector: FOCUS_SCREEN },
    { kind: "click-target", selector: '.call-tile[data-kind="screen"][data-state="screen-watched"] [data-call-part="stop-watching"]' },
    { kind: "wait-for", selector: WATCH_CARD },
    { kind: "wait-for", selector: LIVE_CAMERA },
    { kind: "wait", ms: 400 },
  ] },
  { id: "call-media-five-focused", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 3, roster: 5, screen: true },
    { kind: "wait-for", selector: WATCH_CARD },
    { kind: "click-target", selector: WATCH_CARD },
    { kind: "wait-for", selector: FOCUS_SCREEN },
    { kind: "wait-for", selector: LIVE_CAMERA },
  ] },
  { id: "call-media-five-mid-transition", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 3, roster: 5, screen: true },
    { kind: "wait-for", selector: WATCH_CARD },
    { kind: "click-target", selector: WATCH_CARD },
    { kind: "wait", ms: 90 },
  ] },
  // The Canvas panel (one floating call panel per Canvas) and the classic host it outranks.
  { id: "call-media-canvas", world: "workspaces-three", route: "/workspaces", steps: [
    { kind: "seed-call-media", cameras: 3, roster: 5, screen: true },
    { kind: "wait-for", selector: WATCH_CARD },
    { kind: "click-target", selector: WATCH_CARD },
    { kind: "wait-for", selector: FOCUS_SCREEN },
    { kind: "navigate", route: "/workspaces" },
    { kind: "wait-for", selector: ".workspace-call-panel .call-tile" },
  ] },
  { id: "call-media-canvas-compact", world: "workspaces-three", route: "/workspaces", steps: [
    { kind: "seed-call-media", cameras: 3, roster: 5, screen: true },
    { kind: "wait-for", selector: WATCH_CARD },
    { kind: "click-target", selector: WATCH_CARD },
    { kind: "navigate", route: "/workspaces" },
    { kind: "wait-for", selector: ".workspace-call-panel .call-tile" },
    { kind: "resize-call-panel", width: 300, height: 210 },
    { kind: "wait-for", selector: ".workspace-call-panel [data-compact-screen]" },
  ] },
  { id: "call-media-canvas-shown-elsewhere", world: "workspaces-three", route: "/workspaces", steps: [
    { kind: "seed-call-media", cameras: 3, roster: 5, screen: true },
    { kind: "wait-for", selector: WATCH_CARD },
    { kind: "click-target", selector: WATCH_CARD },
    { kind: "navigate", route: "/workspaces" },
    { kind: "wait-for", selector: ".workspace-call-panel .call-tile" },
    { kind: "wait-for", selector: '[data-workspace-window="window-1"] .workspace-voice [role="status"]' },
  ] },

  {
    id: "voice-stage-not-joined",
    world: "default",
    route: TOKYO_LOUNGE_ROUTE,
  },
  {
    id: "voice-stage",
    world: "voice-connected",
    route: TOKYO_LOUNGE_ROUTE,
  },
  {
    id: "voice-stage-reconnecting",
    world: "voice-reconnecting",
    route: TOKYO_LOUNGE_ROUTE,
  },
  {
    id: "voice-stage-ptt-transmitting",
    world: "voice-ptt-transmitting",
    route: TOKYO_LOUNGE_ROUTE,
  },
  {
    // 25 total (24 crowd names plus this device): P3's and P5's storm check
    // (round 5, item 6), speaking churn included (scoped-voice.mjs's
    // `STORM_SPEAKING_FRAMES`).
    id: "voice-stage-storm",
    world: "voice-storm",
    route: TOKYO_LOUNGE_ROUTE,
  },
  {
    // This device stays connected to Tokyo Crew's Lounge while the route
    // itself is a different Space, reached the only way one Space becomes
    // another: a portal. The voice panel (the footer's mini bar) has to keep
    // showing that connection under a Space it has nothing to do with.
    id: "voice-panel-through-portal",
    world: "voice-connected",
    route: `/spaces/${spaceId("istanbul")}/channels/${channelId("istanbul", "genel")}`,
  },
];

for (const scenario of VOICE_SCENARIOS) {
  if (scenario.id.startsWith("call-media-")) scenario.steps.push({ kind: "assert-call-layout" });
}
