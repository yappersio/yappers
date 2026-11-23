// The scenario catalogue of the DM voice calls (`features/messages/calls/`, test round 1, wave 3):
// the incoming call card over another route and over a voice channel, the call's view in the
// conversation while it rings out and while it runs (with the call panel in the nav footer), and
// the calls' lines in the timeline. Each id names the world (`fixtures/dm-calls.mjs`) that starts
// in the call.

import { accountId, channelId, spaceId } from "../ids.mjs";

const TOKYO_GENERAL_ROUTE = `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`;
const AIKO_ROUTE = `/messages/classic/${accountId("aiko")}`;
// Aiko's chat starts locked in the preview (the chat lock's default), so the caller's own
// permission state opens Kenji's chat, which is not.
const KENJI_ROUTE = `/messages/classic/${accountId("kenji")}`;

export const DM_CALLS_SCENARIOS = [
  { id: "dm-video-header", world: "dm-video-header", route: AIKO_ROUTE },
  { id: "dm-video-profile", world: "dm-video-header", route: AIKO_ROUTE, steps: [
    { kind: "click-target", selector: "[data-focus-origin=conversation-profile-trigger]:visible" },
    { kind: "wait-for", selector: "[data-profile-account-id] [data-kind=friend]" },
    { kind: "wait-for", selector: "[data-profile-account-id] [data-part=hints] [data-user-text]" },
  ] },
  { id: "dm-profile-safety-words", world: "dm-video-header", route: KENJI_ROUTE, steps: [
    { kind: "click-target", selector: "[data-focus-origin=conversation-profile-trigger]" },
    { kind: "wait-for", selector: "[data-profile-account-id] [data-kind=friend]" },
    { kind: "click-target", selector: "[data-friend-safety-verify]" },
    { kind: "wait-for", selector: "[data-scope=friend-safety][data-part=words]" },
    { kind: "wait", ms: 600 },
  ] },
  { id: "dm-profile-safety-words-mismatch", world: "dm-video-header", route: KENJI_ROUTE, steps: [
    { kind: "click-target", selector: "[data-focus-origin=conversation-profile-trigger]" },
    { kind: "wait-for", selector: "[data-profile-account-id] [data-kind=friend]" },
    { kind: "click-target", selector: "[data-friend-safety-verify]" },
    { kind: "click-target", selector: "[data-friend-safety-mismatch]" },
    { kind: "wait-for", selector: "[data-scope=friend-safety][data-part=warning]" },
    { kind: "wait", ms: 600 },
  ] },
  { id: "dm-profile-safety-words-verified", world: "dm-video-header", route: KENJI_ROUTE, steps: [
    { kind: "click-target", selector: "[data-focus-origin=conversation-profile-trigger]" },
    { kind: "wait-for", selector: "[data-profile-account-id] [data-kind=friend]" },
    { kind: "click-target", selector: "[data-friend-safety-verify]" },
    { kind: "click-target", selector: "[data-friend-safety-match]" },
    { kind: "wait-for", selector: "[data-scope=friend-safety][data-state=verified]" },
    { kind: "click-target", selector: "[data-friend-safety-close]" },
    { kind: "wait-for", selector: "[data-friend-safety-verified]" },
    { kind: "wait", ms: 600 },
  ] },
  { id: "dm-video-space-header", world: "dm-video-header", route: TOKYO_GENERAL_ROUTE },
  { id: "dm-video-bell", world: "dm-video-header", route: "/people" },
  { id: "dm-video-group-profile", world: "default", route: "/messages", steps: [
    { kind: "seed-group-controls" },
    { kind: "wait-for", selector: ".group-chat-stage textarea" },
    { kind: "click-target", selector: "[data-chat-identity]:not([disabled])" },
    { kind: "wait-for", selector: ".group-info-drawer" },
  ] },
  { id: "dm-video-group-header", world: "default", route: "/messages",
    steps: [{ kind: "seed-group-controls" }] },
  { id: "dm-video-locked", world: "dm-video-incoming", route: AIKO_ROUTE, steps: [
    { kind: "seed-inbox", variant: "dm-video-lock" },
    { kind: "wait-for", selector: "[data-scope=lock][data-part=ring]" },
  ] },
  { id: "dm-video-incoming", world: "dm-video-incoming", route: AIKO_ROUTE },
  { id: "dm-video-missed", world: "dm-video-missed", route: "/messages", steps: [
    { kind: "seed-inbox", variant: "dm-video" },
    { kind: "click-target", selector: "[data-inbox-bell]" },
    { kind: "scroll-target", selector: "[data-inbox-kind='missedCall']" },
  ] },
  { id: "dm-call-incoming", world: "dm-call-incoming", route: TOKYO_GENERAL_ROUTE },
  { id: "dm-call-incoming-in-voice", world: "dm-call-incoming-in-voice", route: TOKYO_GENERAL_ROUTE },
  { id: "dm-call-ringing-out", world: "dm-call-ringing-out", route: AIKO_ROUTE },
  { id: "dm-call-permission-caller", world: "dm-call-permission-caller", route: KENJI_ROUTE, steps: [
    // The preview's locked-chat read failure raises a two-second toast on mount; let it go.
    { kind: "wait", ms: 2_500 },
    { kind: "wait-for", selector: "[data-call-kind=voice]:not([aria-disabled=true])" },
    { kind: "click-target", selector: "[data-call-kind=voice]" },
    { kind: "wait-for", selector: "[data-call-permission=microphone]" },
  ] },
  { id: "dm-call-permission-callee", world: "dm-call-permission-callee",
    route: TOKYO_GENERAL_ROUTE, steps: [
      { kind: "wait", ms: 2_500 },
      { kind: "wait-for", selector: "[data-scope=dm-call-card] [data-part=actions] button" },
      // Accept is the card's second action, after Decline, in every language.
      { kind: "click-target", selector: "[data-scope=dm-call-card] [data-part=actions] button:last-child" },
      // Accepting opens Aiko's conversation, which the preview starts locked; open it behind the card.
      { kind: "wait-for", selector: "[data-locked-chat-gate] button" },
      { kind: "click-target", selector: "[data-locked-chat-gate] button" },
      // The chat's first read after opening raises the preview's two-second failure toast.
      { kind: "wait", ms: 2_500 },
      { kind: "wait-for", selector: "[data-scope=dm-call-card][data-allow=microphone]" },
    ] },
  { id: "dm-call-native-permission", world: "dm-call-native-permission",
    route: AIKO_ROUTE, steps: [
      // The shell's call card follows every route; wait for the permission state to settle.
      { kind: "wait-for", selector: "[data-allow=microphone]" },
    ] },
  { id: "dm-call-native-denied", world: "dm-call-native-denied",
    route: AIKO_ROUTE, steps: [
      { kind: "wait-for", selector: "[data-permission=denied]" },
    ] },
  { id: "dm-call-in-call", world: "dm-call-in-call", route: AIKO_ROUTE },
  { id: "dm-call-log", world: "dm-call-log", route: AIKO_ROUTE },
];
