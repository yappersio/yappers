// The soundboard's scenario catalogue (design 2026-11-18 soundboard.md section 6): the call bar's
// panel open in a Space call on each pack tab, the playing chip after a play, Space settings >
// Sounds, and the upload dialog. The preview backend's soundboard is `scoped-soundboard.mjs`.

import { channelId, spaceId } from "../ids.mjs";

const TOKYO_LOUNGE_ROUTE = `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "lounge")}`;
const TOKYO_ROUTE = `/spaces/${spaceId("tokyo")}`;
// The stage bar's key, on a desktop and a phone alike (the phone's strip hides on the call's page).
const SOUNDBOARD_BUTTON = '[data-scope="call-stage"] [data-call-part="soundboard"]:not([aria-disabled="true"])';
const PANEL_KEY = '[data-voice-part="panel-soundboard"]:not([aria-disabled="true"]):not(:disabled)';
const OPEN_PANEL = [
  { kind: "seed-call-media", cameras: 0, roster: 3 },
  { kind: "wait-for", selector: SOUNDBOARD_BUTTON },
  { kind: "click-target", selector: SOUNDBOARD_BUTTON },
  { kind: "wait-for", selector: ".soundboard-grid" },
  { kind: "wait", ms: 600 },
];
const OPEN_SOUNDS_SETTINGS = [
  { kind: "click-target", selector: '[data-scope="space-nav"] [data-part="actions"] button[aria-haspopup="menu"]' },
  { kind: "wait", ms: 300 },
  { kind: "click", role: "menuitem", nameKey: "scopedSpaces.spaceSettings" },
  { kind: "wait", ms: 700 },
  { kind: "click-target", selector: '[data-space-settings] [data-section="sounds"]' },
  { kind: "wait-for", selector: ".space-sounds-list" },
  { kind: "scroll-target", selector: ".space-sounds" },
  { kind: "wait", ms: 500 },
];

export const SOUNDBOARD_SCENARIOS = [
  { id: "soundboard-panel", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: OPEN_PANEL },
  // A full pack (48 sounds, long names): only the bank scrolls, the search filters it.
  { id: "soundboard-panel-48", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: OPEN_PANEL },
  { id: "soundboard-panel-48-scrolled", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    ...OPEN_PANEL,
    { kind: "scroll-target", selector: ".soundboard-grid > :last-child" },
    { kind: "wait", ms: 400 },
  ] },
  { id: "soundboard-panel-48-search", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    ...OPEN_PANEL,
    { kind: "fill", selector: ".soundboard-search input", value: "sikayet" },
    { kind: "wait", ms: 400 },
  ] },
  // "My sounds": the account's own library, one clip still on another device.
  { id: "soundboard-panel-personal", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    ...OPEN_PANEL,
    { kind: "click", role: "tab", nameKey: "voice.soundboard.tabPersonal" },
    { kind: "wait", ms: 500 },
  ] },
  { id: "soundboard-panel-default", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    ...OPEN_PANEL,
    { kind: "click", role: "tab", nameKey: "voice.soundboard.tabDefault" },
    { kind: "wait", ms: 500 },
  ] },
  { id: "soundboard-panel-favourites", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    ...OPEN_PANEL,
    { kind: "click", role: "tab", nameKey: "voice.soundboard.tabFavourites" },
    { kind: "wait", ms: 500 },
  ] },
  // A play: the pad lit with its meter running, and the chip above the bar.
  { id: "soundboard-playing", world: "voice-connected", route: TOKYO_LOUNGE_ROUTE, steps: [
    ...OPEN_PANEL,
    { kind: "click-target", selector: '.soundboard-pad[data-state="ready"] [data-soundboard-pad]' },
    { kind: "wait", ms: 400 },
  ] },
  // The voice panel's own Soundboard key, among the card's keys, and its panel opened from there.
  { id: "soundboard-voice-panel", world: "voice-connected", route: TOKYO_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 0, roster: 3 },
    { kind: "wait-for", selector: PANEL_KEY },
    { kind: "wait", ms: 600 },
  ] },
  { id: "soundboard-voice-panel-open", world: "voice-connected", route: TOKYO_ROUTE, steps: [
    { kind: "seed-call-media", cameras: 0, roster: 3 },
    { kind: "wait-for", selector: PANEL_KEY },
    { kind: "click-target", selector: PANEL_KEY },
    { kind: "wait-for", selector: ".soundboard-grid" },
    { kind: "wait", ms: 600 },
  ] },
  { id: "soundboard-settings", world: "default", route: TOKYO_ROUTE, steps: OPEN_SOUNDS_SETTINGS },
  { id: "soundboard-upload", world: "default", route: TOKYO_ROUTE, steps: [
    ...OPEN_SOUNDS_SETTINGS,
    { kind: "click-target", selector: '[data-sound-action="add"]' },
    { kind: "wait", ms: 700 },
  ] },
];
