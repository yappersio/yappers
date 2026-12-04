// P5's scenario catalogue (hub-rebuild-plan.md 6.3), for the Discord-like
// voice stage (`features/scopedSpaces/ScopedVoiceStage.tsx` and friends), and
// M6's call stage (`features/calls/CallSurface.tsx`): one tile grid, every
// tile state, focus, paging, the Space Watch card and the Canvas panel.

import { accountId, channelId, spaceId } from "../ids.mjs";

const TOKYO_LOUNGE_ROUTE = `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "lounge")}`;
const AIKO_ROUTE = `/messages/classic/${accountId("aiko")}`;
/** Aiko's chat starts locked in the preview; its gate opens it, then the call strip shows. */
const OPEN_AIKO_CHAT = [
  { kind: "wait-for", selector: "[data-locked-chat-gate] button" },
  { kind: "click-target", selector: "[data-locked-chat-gate] button" },
  // The chat's first read after opening raises the preview's two-second failure toast.
  { kind: "wait", ms: 2_500 },
  { kind: "wait-for", selector: "[data-call-expansion] .call-surface" },
];

/** The live camera pictures in the call stage. */
const LIVE_CAMERA = '.call-surface .call-tile[data-kind="camera"][data-state="live"]';
const LIVE_SCREEN = '.call-surface .call-tile[data-kind="screen"][data-state="screen-watched"]';
const FOCUS_SCREEN = '.call-surface[data-focus] .call-focus .call-tile[data-kind="screen"]';
const FOCUS_CAMERA = '.call-surface[data-focus] .call-focus .call-tile[data-kind="camera"]';
/** A live screen in the grid enlarges on Watch; a second live screen switches on Switch. */
const SCREEN_WATCH = `${LIVE_SCREEN} [data-call-part="watch"]`;
const SECOND_SCREEN = '.call-tile[data-state="screen-not-watched"] [data-call-part="switch"]';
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
  // M6 round 4: calls with no picture at all and a mixed call. Every tile keeps one box in every
  // look, centred above the call bar, with the avatar whole inside it.
  ...[1, 2, 4, 8].map(roster => ({ id: `call-media-voice-${roster + 1}`,
    world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
      { kind: "seed-call-media", cameras: 0, roster },
      { kind: "assert-call-roster", count: roster + 1 },
      { kind: "wait", ms: 400 },
    ] })),
  { id: "call-media-voice-mixed", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    // The page's screen-share listener stands before a seed announces its pictures; the stage
    // mounts again on the announced streams so the two cameras bind.
    { kind: "wait", ms: 1200 },
    { kind: "seed-call-media", cameras: 2, roster: 4 },
    { kind: "wait", ms: 1000 },
    { kind: "navigate", route: "/devices" },
    { kind: "wait", ms: 400 },
    { kind: "navigate", route: TOKYO_LOUNGE_ROUTE },
    { kind: "assert-call-media", cameras: 2 },
    { kind: "assert-call-roster", count: 5 },
    { kind: "wait", ms: 400 },
  ] },
  // The owner's case (2026-11-19): a direct call with no cameras is a strip of two equal squares
  // over the conversation, the chat at full width under it.
  { id: "call-media-dm-voice", world: "dm-call-in-call", route: AIKO_ROUTE, steps: [
    ...OPEN_AIKO_CHAT,
    { kind: "wait-for", selector: ".call-grid[data-voice-strip] > .call-tile" },
    { kind: "wait", ms: 400 },
  ] },
  // The same call with Aiko's camera on: the strip grows to show the picture, the chat under it.
  { id: "call-media-dm-camera", world: "dm-call-in-call", route: AIKO_ROUTE, steps: [
    // The stream is announced before the chat opens, so the stage mounts with the camera bound.
    { kind: "wait", ms: 1200 },
    { kind: "seed-call-media", cameras: 1, dm: true },
    { kind: "wait", ms: 1000 },
    ...OPEN_AIKO_CHAT,
    { kind: "wait-for", selector: LIVE_CAMERA },
    { kind: "wait", ms: 600 },
  ] },
  // The same strip enlarged to the large stage (the chat hides until Shrink).
  { id: "call-media-dm-large", world: "dm-call-in-call", route: AIKO_ROUTE, steps: [
    ...OPEN_AIKO_CHAT,
    { kind: "ensure-call-size", large: true },
    { kind: "wait", ms: 500 },
  ] },
  // A Space voice channel with two connected and no cameras: the strip over the channel's chat.
  { id: "call-media-voice-owner", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 0, roster: 1 },
    { kind: "assert-call-roster", count: 2 },
    { kind: "ensure-context-closed" },
    { kind: "wait", ms: 400 },
  ] },
  // The same voice channel before this device joins: the stage's own participant cards, with a
  // narrow stage (members open) and a long name on the fifth tile.
  ...[[2, "2"], [5, "5"]].map(([roster, id]) => ({ id: `call-media-voice-stage-${id}`,
    world: "default", route: TOKYO_LOUNGE_ROUTE, steps: [
      { kind: "seed-call-media", cameras: 0, roster, joined: false },
      { kind: "ensure-context-open" },
      { kind: "wait-for", selector: ".hub-part-tiles > .hub-scope-voice-tile" },
      { kind: "wait", ms: 600 },
    ] })),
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
  // No Watch gate: the Space's screen opens at once, and Watch only enlarges it (acceptance: a
  // watched screen never replaces the cameras). A second live screen is a live Switch card.
  { id: "call-media-second-screen", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 2, roster: 5, screens: 2 },
    { kind: "wait-for", selector: LIVE_SCREEN },
    { kind: "wait-for", selector: SECOND_SCREEN },
  ] },
  { id: "call-media-screen-focus", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 3, roster: 5, screen: true },
    { kind: "wait-for", selector: LIVE_SCREEN },
    { kind: "wait-for", selector: LIVE_CAMERA },
    { kind: "click-target", selector: SCREEN_WATCH },
    { kind: "wait-for", selector: FOCUS_SCREEN },
    { kind: "wait-for", selector: LIVE_CAMERA },
  ] },
  { id: "call-media-focus-pin", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 2, roster: 3 }, { kind: "assert-call-media", cameras: 2 },
    { kind: "wait-for", selector: LIVE_CAMERA },
    { kind: "click-target", selector: `${LIVE_CAMERA} [data-call-part="pin"]` },
    { kind: "wait-for", selector: FOCUS_CAMERA },
  ] },
  // The owner's acceptance shot: a 5-person call with 3 cameras and 1 screen, unfocused (the
  // screen live in its grid tile, no click), focused (Watch), and mid-transition (the 250 ms FLIP).
  { id: "call-media-five-unfocused", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 3, roster: 5, screen: true },
    { kind: "wait-for", selector: LIVE_SCREEN },
    { kind: "wait-for", selector: LIVE_CAMERA },
    { kind: "wait", ms: 400 },
  ] },
  { id: "call-media-five-focused", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 3, roster: 5, screen: true },
    { kind: "wait-for", selector: LIVE_SCREEN },
    { kind: "click-target", selector: SCREEN_WATCH },
    { kind: "wait-for", selector: FOCUS_SCREEN },
    { kind: "wait-for", selector: LIVE_CAMERA },
  ] },
  { id: "call-media-five-mid-transition", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 3, roster: 5, screen: true },
    { kind: "wait-for", selector: LIVE_SCREEN },
    { kind: "click-target", selector: SCREEN_WATCH },
    { kind: "wait", ms: 90 },
  ] },
  // Enlarged: the large stage takes the whole place and the chat hides; Shrink returns the strip.
  { id: "call-media-five-large", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 3, roster: 5, screen: true },
    { kind: "wait-for", selector: LIVE_SCREEN },
    { kind: "click-target", selector: SCREEN_WATCH },
    { kind: "wait-for", selector: FOCUS_SCREEN },
    { kind: "ensure-call-size", large: true },
    { kind: "wait", ms: 500 },
  ] },
  { id: "call-media-voice-large", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 0, roster: 4 },
    { kind: "assert-call-roster", count: 5 },
    { kind: "ensure-call-size", large: true },
    { kind: "wait", ms: 500 },
  ] },
  // The Canvas panel (one floating call panel per Canvas) and the classic host it outranks.
  { id: "call-media-canvas", world: "workspaces-three", route: "/workspaces", steps: [
    { kind: "seed-call-media", cameras: 3, roster: 5, screen: true },
    { kind: "wait-for", selector: LIVE_SCREEN },
    { kind: "click-target", selector: SCREEN_WATCH },
    { kind: "wait-for", selector: FOCUS_SCREEN },
    { kind: "navigate", route: "/workspaces" },
    { kind: "wait-for", selector: ".workspace-call-panel .call-tile" },
  ] },
  { id: "call-media-canvas-compact", world: "workspaces-three", route: "/workspaces", steps: [
    { kind: "seed-call-media", cameras: 3, roster: 5, screen: true },
    { kind: "wait-for", selector: LIVE_SCREEN },
    { kind: "click-target", selector: SCREEN_WATCH },
    { kind: "navigate", route: "/workspaces" },
    { kind: "wait-for", selector: ".workspace-call-panel .call-tile" },
    { kind: "resize-call-panel", width: 300, height: 210 },
    { kind: "wait-for", selector: ".workspace-call-panel [data-compact-screen]" },
  ] },
  { id: "call-media-canvas-shown-elsewhere", world: "workspaces-three", route: "/workspaces", steps: [
    { kind: "seed-call-media", cameras: 3, roster: 5, screen: true },
    { kind: "wait-for", selector: LIVE_SCREEN },
    { kind: "click-target", selector: SCREEN_WATCH },
    { kind: "navigate", route: "/workspaces" },
    { kind: "wait-for", selector: ".workspace-call-panel .call-tile" },
    { kind: "wait-for", selector: '[data-workspace-window="window-1"] .workspace-voice [role="status"]' },
  ] },

  // Voice-layout audit: every state with names that stress a tile (long, right-to-left, emoji,
  // CJK, no break point, two letters), at the sizes the audit asks for.
  ...[3, 6, 12].map(people => ({ id: `vl-group-${people}`, world: "default", route: "/messages", steps: [
    { kind: "seed-call-media", cameras: 0, roster: people - 1, group: true, names: "stress" },
    { kind: "assert-call-roster", count: people },
    { kind: "wait", ms: 500 },
  ] })),
  ...[3, 6, 12].map(people => ({ id: `vl-group-cams-${people}`, world: "default", route: "/messages", steps: [
    { kind: "seed-call-media", cameras: Math.floor(people / 2), roster: people - 1, group: true, names: "stress" },
    { kind: "wait-for", selector: LIVE_CAMERA },
    { kind: "wait", ms: 500 },
  ] })),
  ...[1, 4, 9, 25].map(people => ({ id: `vl-stage-${people}`, world: "voice-connected",
    route: TOKYO_LOUNGE_ROUTE, steps: [
      { kind: "seed-call-media", cameras: 0, roster: people - 1, names: "stress" },
      { kind: "assert-call-roster", count: people },
      { kind: "wait", ms: 600 },
    ] })),
  ...[1, 4, 9, 25].map(people => ({ id: `vl-stage-away-${people}`, world: "default",
    route: TOKYO_LOUNGE_ROUTE, steps: [
      { kind: "seed-call-media", cameras: 0, roster: people, joined: false, names: "stress" },
      { kind: "ensure-context-closed" },
      { kind: "wait", ms: 700 },
    ] })),
  ...[1, 4, 9, 25].map(people => ({ id: `vl-stage-cams-${people}`, world: "voice-connected",
    route: TOKYO_LOUNGE_ROUTE, steps: [
      { kind: "seed-call-media", cameras: Math.max(1, Math.floor(people / 3)), roster: people - 1, names: "stress" },
      { kind: "wait-for", selector: LIVE_CAMERA },
      { kind: "wait", ms: 600 },
    ] })),
  // The direct call's states, behind Aiko's chat lock: ringing out, ringing in, a share to watch.
  { id: "vl-dm-ringing-out", world: "dm-call-ringing-out", route: AIKO_ROUTE, steps: [
    { kind: "wait-for", selector: "[data-locked-chat-gate] button" },
    { kind: "click-target", selector: "[data-locked-chat-gate] button" },
    { kind: "wait", ms: 3_000 },
  ] },
  { id: "vl-dm-incoming", world: "dm-call-incoming", route: AIKO_ROUTE, steps: [
    { kind: "wait-for", selector: "[data-locked-chat-gate] button" },
    { kind: "click-target", selector: "[data-locked-chat-gate] button" },
    { kind: "wait", ms: 3_000 },
  ] },
  { id: "vl-dm-screen", world: "screen-share-dm", route: AIKO_ROUTE, steps: [
    ...OPEN_AIKO_CHAT, { kind: "wait", ms: 800 },
  ] },
  { id: "vl-dm-screen-watching", world: "screen-share-dm", route: AIKO_ROUTE, steps: [
    ...OPEN_AIKO_CHAT,
    { kind: "click-target", selector: 'button.hub-scope-live-badge[data-mode="watch"], [data-call-part="watch"]' },
    { kind: "wait", ms: 2_500 },
  ] },
  { id: "vl-dm-screen-large", world: "screen-share-dm", route: AIKO_ROUTE, steps: [
    ...OPEN_AIKO_CHAT,
    { kind: "click-target", selector: 'button.hub-scope-live-badge[data-mode="watch"], [data-call-part="watch"]' },
    { kind: "wait", ms: 2_000 },
    { kind: "ensure-call-size", large: true },
    { kind: "wait", ms: 600 },
  ] },
  // The 25-person, 5-camera call without the layout assertion, to see what it measures.
  { id: "vl-roster-25", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 5, roster: 25 },
    { kind: "assert-call-roster", count: 26 },
    { kind: "wait", ms: 800 },
  ] },
  // The channel sidebar's participant list with 25 people (speaking, muted, long names).
  { id: "vl-sidebar-25", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 0, roster: 24, names: "stress" },
    { kind: "assert-call-roster", count: 25 },
    { kind: "scroll-target", selector: ".hub-scope-voice-channel.hub-part-participants > :last-child" },
    { kind: "wait", ms: 600 },
  ] },
  { id: "vl-screen-strip", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 3, roster: 8, screen: true, names: "stress" },
    { kind: "wait-for", selector: LIVE_SCREEN },
    { kind: "click-target", selector: SCREEN_WATCH },
    { kind: "wait-for", selector: FOCUS_SCREEN },
    { kind: "wait", ms: 600 },
  ] },
  { id: "vl-screen-strip-many", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 5, roster: 24, screen: true, names: "stress" },
    { kind: "wait-for", selector: LIVE_SCREEN },
    { kind: "click-target", selector: SCREEN_WATCH },
    { kind: "wait-for", selector: FOCUS_SCREEN },
    { kind: "wait", ms: 600 },
  ] },
  { id: "vl-screen-large", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 3, roster: 8, screen: true, names: "stress" },
    { kind: "wait-for", selector: LIVE_SCREEN },
    { kind: "click-target", selector: SCREEN_WATCH },
    { kind: "wait-for", selector: FOCUS_SCREEN },
    { kind: "ensure-call-size", large: true },
    { kind: "wait", ms: 600 },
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
