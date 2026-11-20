// The scenario catalogue of mini apps (note 33, S4): Kenji's conversation with two app cards (one
// with a summary, one fresh), the same on a platform that cannot run apps, the runner pane open in
// the DM and over a Space channel, the native view's stand-in hidden under a menu and under the
// lock screen, Add app with the catalog's GitHub notice, the list and one app, and App info.
// `webxdc-backend.mjs` seeds the messages for every id starting with `webxdc`.

import { accountId, channelId, spaceId } from "../ids.mjs";

const KENJI_ROUTE = `/messages/classic/${accountId("kenji")}`;
const TOKYO_GENERAL_ROUTE = `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`;
const click = (role, nameKey) => ({ kind: "click", role, nameKey });

const SHOW_CARDS = [
  { kind: "wait-for", selector: "[data-scope=webxdc-card][data-state=idle] button" },
  { kind: "scroll-target", selector: "[data-scope=webxdc-card]" },
];
const OPEN_APP_ONLY = [
  { kind: "wait-for", selector: "[data-scope=webxdc-card][data-state=idle] button" },
  { kind: "click-target", selector: "[data-scope=webxdc-card][data-state=idle] [data-part=action] button" },
  { kind: "wait-for", selector: "[data-scope=webxdc-pane][data-phase=open]" },
  { kind: "wait", ms: 500 },
];
const OPEN_APP = [...SHOW_CARDS, ...OPEN_APP_ONLY];
const OPEN_ADD = [
  ...SHOW_CARDS,
  { kind: "click-target", selector: "[data-scope=composer][data-part=leading] button" },
  click("menuitem", "webxdc.addApp"),
  { kind: "wait-for", selector: "[data-scope=webxdc-add][data-part=choices]" },
];
const BROWSE = [
  ...OPEN_ADD,
  { kind: "click-target", selector: "[data-scope=webxdc-add][data-part=choices] li:nth-child(2) button" },
];

export const WEBXDC_SCENARIOS = [
  { id: "webxdc-card", world: "default", route: KENJI_ROUTE, steps: SHOW_CARDS },
  { id: "webxdc-card-unavailable", world: "default", route: KENJI_ROUTE, params: { webxdc: "unavailable" }, steps: [
    { kind: "wait-for", selector: "[data-scope=webxdc-card][data-state=unavailable]" },
    { kind: "scroll-target", selector: "[data-scope=webxdc-card]" },
  ] },
  { id: "webxdc-pane-dm", world: "default", route: KENJI_ROUTE, steps: OPEN_APP },
  // S5: a group or Space text channel's app, its card in #general and its pane.
  { id: "webxdc-card-channel", world: "default", route: TOKYO_GENERAL_ROUTE, steps: SHOW_CARDS },
  { id: "webxdc-pane-channel", world: "default", route: TOKYO_GENERAL_ROUTE, steps: OPEN_APP },
  { id: "webxdc-pane-space", world: "default", route: KENJI_ROUTE, steps: [
    ...OPEN_APP_ONLY,
    { kind: "navigate", route: TOKYO_GENERAL_ROUTE },
    { kind: "wait", ms: 900 },
  ] },
  { id: "webxdc-pane-menu", world: "default", route: KENJI_ROUTE, steps: [
    ...OPEN_APP,
    { kind: "click-target", selector: "[data-scope=composer][data-part=leading] button" },
    { kind: "wait", ms: 400 },
  ] },
  { id: "webxdc-pane-lock", world: "default", route: KENJI_ROUTE, params: { lock: "set" }, steps: [
    ...OPEN_APP,
    // The lock shortcut, as the full-height phone sheet covers the lock button.
    { kind: "key", key: "l", ctrl: true },
    { kind: "wait", ms: 900 },
  ] },
  { id: "webxdc-info", world: "default", route: KENJI_ROUTE, steps: [
    ...OPEN_APP,
    click("button", "webxdc.paneInfo"),
    { kind: "wait", ms: 500 },
  ] },
  { id: "webxdc-add", world: "default", route: KENJI_ROUTE, steps: [...OPEN_ADD, { kind: "wait", ms: 400 }] },
  { id: "webxdc-catalog-confirm", world: "default", route: KENJI_ROUTE, steps: [
    ...BROWSE,
    { kind: "wait-for", selector: "[data-scope=webxdc-add][data-part=privacy]" },
    { kind: "wait", ms: 400 },
  ] },
  { id: "webxdc-catalog-list", world: "default", route: KENJI_ROUTE, params: { catalog: "confirmed" }, steps: [
    ...BROWSE,
    { kind: "wait-for", selector: "[data-scope=webxdc-add][data-part=apps]" },
    { kind: "wait", ms: 400 },
  ] },
  { id: "webxdc-catalog-details", world: "default", route: KENJI_ROUTE, params: { catalog: "confirmed" }, steps: [
    ...BROWSE,
    { kind: "wait-for", selector: "[data-scope=webxdc-add][data-part=apps]" },
    { kind: "click-target", selector: "[data-scope=webxdc-add][data-part=app]" },
    { kind: "wait-for", selector: "[data-scope=webxdc-add][data-part=details]" },
    { kind: "wait", ms: 400 },
  ] },
];
