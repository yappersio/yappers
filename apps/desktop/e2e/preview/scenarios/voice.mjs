// P5's scenario catalogue (hub-rebuild-plan.md 6.3), for the Discord-like
// voice stage (`features/scopedSpaces/ScopedVoiceStage.tsx` and friends).

import { channelId, spaceId } from "../ids.mjs";

const TOKYO_LOUNGE_ROUTE = `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "lounge")}`;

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
  { id: "call-media-paged", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 5 }, { kind: "assert-call-media", cameras: 5 },
    { kind: "click-target", selector: ".call-media-pager button:last-of-type" },
    { kind: "assert-call-media", cameras: 5, page: 1 },
  ] },
  ...["collapsed", "away"].map(state => ({ id: `call-media-group-${state}`, world: "default", route: "/messages", steps: [
    { kind: "seed-call-media", cameras: 3, group: true }, { kind: "assert-call-media", cameras: 3 },
    state === "away" ? { kind: "navigate", route: "/people" } :
      { kind: "click-target", selector: ".call-strip-summary" },
    { kind: "assert-call-media", cameras: 0, collapsed: true },
  ] })),
  ...["expanded", "collapsed", "away"].map(state => ({ id: `call-media-dm-${state}`, world: "dm-call-in-call",
    route: "/messages", steps: [
      { kind: "seed-call-media", cameras: 1, dm: true }, { kind: "assert-call-media", cameras: 1, dm: true },
      ...(state === "expanded" ? [] : [state === "away" ? { kind: "navigate", route: "/people" } :
        { kind: "click-target", selector: ".call-strip-summary" },
        { kind: "assert-call-media", cameras: 0, collapsed: true, dm: true }]),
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
    { kind: "wait-for", selector: "[data-call-camera-grid] .hub-camera-peer[data-playing]" },
    { kind: "click-target", selector: "[data-call-strip][data-expanded=true] .call-strip-summary" },
    { kind: "assert-call-media", cameras: 0, collapsed: true },
  ] },
  { id: "call-media-away", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 3 },
    { kind: "wait-for", selector: "[data-call-camera-grid] .hub-camera-peer[data-playing]" },
    { kind: "navigate", route: "/people" },
    { kind: "assert-call-media", cameras: 0, collapsed: true },
  ] },
  { id: "call-media-group", world: "default", route: "/messages", steps: [
    { kind: "seed-call-media", cameras: 3, group: true },
    { kind: "wait-for", selector: "[data-call-camera-grid] .hub-camera-peer[data-playing]" },
  ] },
  { id: "call-media-consent", world: "default", route: "/messages", steps: [
    { kind: "seed-call-media", cameras: 3, group: true, joined: false },
    { kind: "wait-for", selector: ".group-incoming-call" },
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
