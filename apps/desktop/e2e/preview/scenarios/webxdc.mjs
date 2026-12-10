// The scenario catalogue of mini apps (note 33, S4): Kenji's conversation with two app cards (one
// with a summary, one fresh), the same on a platform that cannot run apps, the runner pane open in
// the DM and over a Space channel, the native view's stand-in hidden under a menu and under the
// lock screen, Add app with the catalog's GitHub notice, the list and one app, and App info.
// `webxdc-backend.mjs` seeds the messages for every id starting with `webxdc`.

import { accountId, channelId, spaceId } from "../ids.mjs";

const KENJI_ROUTE = `/messages/classic/${accountId("kenji")}`;
const TOKYO_GENERAL_ROUTE = `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`;
// S6: Tokyo's app room (seeded by `webxdc-backend.mjs`).
const TOKYO_ROOM_ROUTE = `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "chess-club")}`;
const SHOW_ROOM = [{ kind: "wait-for", selector: "[data-scope=webxdc-room][data-part=root][data-state]" }, { kind: "wait", ms: 400 }];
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
// 2026-11-23: the safety gate stops the click before the pane; the first app shows it.
const OPEN_FIRST_APP = [
  { kind: "wait-for", selector: "[data-scope=webxdc-card][data-state=idle] button" },
  { kind: "click-target", selector: "[data-scope=webxdc-card][data-state=idle] [data-part=action] button" },
];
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

// 2026-11-29: the Events Yapp asks for notifications; its card, the gate, App info, the pinned strip.
const EVENTS_CARD = "[data-scope=webxdc-card]:has-text(\"Events\")";
const OPEN_EVENTS = [
  { kind: "wait-for", selector: `${EVENTS_CARD} [data-part=action] button` },
  { kind: "click-target", selector: `${EVENTS_CARD} [data-part=action] button` },
];

export const WEBXDC_SCENARIOS = [
  { id: "webxdc-trust-events", world: "default", route: KENJI_ROUTE, params: { webxdc: "intro-accepted", yapp: "events" }, steps: [
    ...OPEN_EVENTS,
    { kind: "wait-for", selector: "[data-scope=webxdc-gate][data-part=trust] dd:has-text(\"reminders\")" },
    { kind: "wait", ms: 400 },
  ] },
  { id: "webxdc-trust-events-off", world: "default", route: KENJI_ROUTE, params: { webxdc: "intro-accepted", yapp: "events", notify: "off" }, steps: [
    ...OPEN_EVENTS,
    { kind: "wait-for", selector: "[data-scope=webxdc-gate][data-part=trust] dd:has-text(\"Settings\")" },
    { kind: "wait", ms: 400 },
  ] },
  { id: "webxdc-permission", world: "default", route: KENJI_ROUTE, params: { webxdc: "intro-accepted", yapp: "events" }, steps: [
    ...OPEN_EVENTS,
    { kind: "wait-for", selector: "[data-scope=webxdc-gate][data-part=trust]" },
    click("button", "webxdc.trustOpen"),
    { kind: "wait-for", selector: "[data-scope=webxdc-gate][data-part=permission]" },
    { kind: "wait", ms: 400 },
  ] },
  { id: "webxdc-pins-dm", world: "default", route: KENJI_ROUTE, params: { yapp: "events" }, steps: [
    { kind: "wait-for", selector: "[data-scope=webxdc-pins][data-part=chip]" },
    { kind: "wait", ms: 400 },
  ] },
  { id: "webxdc-pins-channel", world: "default", route: TOKYO_GENERAL_ROUTE, params: { pins: "yapps" }, steps: [
    { kind: "wait-for", selector: "[data-scope=webxdc-pins][data-part=chip]" },
    { kind: "wait", ms: 400 },
  ] },
  { id: "webxdc-events-pane", world: "default", route: KENJI_ROUTE, params: { yapp: "events", notify: "granted" }, steps: [
    { kind: "wait-for", selector: "[data-scope=webxdc-pins][data-part=chip]" },
    { kind: "click-target", selector: "[data-scope=webxdc-pins][data-part=chip]" },
    { kind: "wait-for", selector: "[data-scope=webxdc-pane][data-phase=open]" },
    { kind: "wait", ms: 600 },
  ] },
  { id: "webxdc-info-events", world: "default", route: KENJI_ROUTE, params: { yapp: "events", notify: "granted" }, steps: [
    { kind: "wait-for", selector: "[data-scope=webxdc-pins][data-part=chip]" },
    { kind: "click-target", selector: "[data-scope=webxdc-pins][data-part=chip]" },
    { kind: "wait-for", selector: "[data-scope=webxdc-pane][data-phase=open]" },
    click("button", "webxdc.paneInfo"),
    { kind: "wait-for", selector: "[role=switch]" },
    { kind: "wait", ms: 400 },
  ] },
  { id: "webxdc-settings-notifications", world: "default", route: "/settings/notifications", steps: [
    { kind: "wait-for", selector: "text=Yapps can send notifications" },
    { kind: "scroll-target", selector: "text=Yapps can send notifications" },
    { kind: "wait", ms: 400 },
  ] },
  { id: "webxdc-card", world: "default", route: KENJI_ROUTE, steps: SHOW_CARDS },
  // 2026-12-10: Bring back to chat: the Yapp message's menu entry, and the reply's compact Yapp card.
  { id: "webxdc-bring-menu", world: "default", route: KENJI_ROUTE, params: { bring: "1" }, steps: [
    ...SHOW_CARDS,
    { kind: "context-menu", selector: "[data-scope=webxdc-card]" },
    { kind: "wait-for", selector: "[role=menuitem]:has-text(\"Bring back to chat\")" },
    { kind: "wait", ms: 300 },
  ] },
  { id: "webxdc-bring-reply", world: "default", route: KENJI_ROUTE, params: { bring: "1" }, steps: [
    { kind: "wait-for", selector: "[data-scope=reply-quote][data-yapp]" },
    { kind: "scroll-target", selector: "[data-scope=reply-quote][data-yapp]" },
    { kind: "wait", ms: 400 },
  ] },
  { id: "webxdc-intro", world: "default", route: KENJI_ROUTE, params: { webxdc: "gate" }, steps: [
    ...OPEN_FIRST_APP,
    { kind: "wait-for", selector: "[data-scope=webxdc-gate][data-part=intro]" },
    { kind: "wait", ms: 400 },
  ] },
  { id: "webxdc-trust", world: "default", route: KENJI_ROUTE, params: { webxdc: "intro-accepted" }, steps: [
    ...OPEN_FIRST_APP,
    { kind: "wait-for", selector: "[data-scope=webxdc-gate][data-part=trust]" },
    { kind: "wait", ms: 400 },
  ] },
  { id: "webxdc-trust-official", world: "default", route: KENJI_ROUTE, params: { webxdc: "catalog-trust" }, steps: [
    ...OPEN_FIRST_APP,
    { kind: "wait-for", selector: "[data-scope=webxdc-gate][data-part=trust]" },
    { kind: "wait", ms: 400 },
  ] },
  { id: "webxdc-card-unavailable", world: "default", route: KENJI_ROUTE, params: { webxdc: "unavailable" }, steps: [
    { kind: "wait-for", selector: "[data-scope=webxdc-card][data-state=unavailable]" },
    { kind: "scroll-target", selector: "[data-scope=webxdc-card]" },
  ] },
  { id: "webxdc-card-webview-outdated", world: "default", route: KENJI_ROUTE, params: { webxdc: "webview-outdated" }, steps: [
    { kind: "wait-for", selector: "[data-scope=webxdc-card][data-state=unavailable]" },
    { kind: "scroll-target", selector: "[data-scope=webxdc-card]" },
  ] },
  { id: "webxdc-pane-dm", world: "default", route: KENJI_ROUTE, steps: OPEN_APP },
  // S5: a group or Space text channel's app, its card in #general and its pane.
  { id: "webxdc-card-channel", world: "default", route: TOKYO_GENERAL_ROUTE, steps: SHOW_CARDS },
  { id: "webxdc-pane-channel", world: "default", route: TOKYO_GENERAL_ROUTE, steps: OPEN_APP },
  // Owner bug 2026-12-04: a start the engine check could not finish says so, with the engine's words.
  { id: "webxdc-pane-engine-check", world: "default", route: TOKYO_GENERAL_ROUTE, params: { webxdc: "engine-check" }, steps: [
    ...SHOW_CARDS, ...OPEN_APP_ONLY.slice(0, 2),
    { kind: "wait-for", selector: "[data-scope=webxdc-pane][data-part=failed-detail]" },
  ] },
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
  // S6: an app room opens straight into its app; empty, as a ledger, for a member who cannot set apps,
  // running in the pane, Change app (Update, through Add app), Replace's confirmation, and App info.
  { id: "webxdc-room", world: "default", route: TOKYO_ROOM_ROUTE, steps: SHOW_ROOM },
  { id: "webxdc-room-empty", world: "default", route: TOKYO_ROOM_ROUTE, params: { approom: "empty" }, steps: SHOW_ROOM },
  { id: "webxdc-room-ledger", world: "default", route: TOKYO_ROOM_ROUTE, params: { approom: "ledger" }, steps: SHOW_ROOM },
  { id: "webxdc-room-member", world: "default", route: TOKYO_ROOM_ROUTE, params: { approom: "member" }, steps: SHOW_ROOM },
  { id: "webxdc-room-running", world: "default", route: TOKYO_ROOM_ROUTE, steps: [
    ...SHOW_ROOM,
    { kind: "click-target", selector: "[data-scope=webxdc-room][data-part=start] button" },
    { kind: "wait-for", selector: "[data-scope=webxdc-pane][data-phase=open]" },
    { kind: "wait", ms: 500 },
  ] },
  // Round C (4.8): the room's Yapp focused with its chat beside it, the chat hidden, and full screen.
  ...[
    ["webxdc-room-focus", [click("button", "webxdc.paneFocus")]],
    ["webxdc-room-focus-chat-hidden", [click("button", "webxdc.paneFocus"), click("button", "webxdc.paneChatHide")]],
    ["webxdc-room-full", [click("button", "webxdc.paneFullScreen")]],
    ["webxdc-channel-focus", [click("button", "webxdc.paneFocus")], TOKYO_GENERAL_ROUTE],
  ].map(([id, layout, route]) => ({
    id, world: "default", route: route ?? TOKYO_ROOM_ROUTE, steps: [
      ...(route === undefined ? [
        ...SHOW_ROOM,
        { kind: "click-target", selector: "[data-scope=webxdc-room][data-part=start] button" },
        { kind: "wait-for", selector: "[data-scope=webxdc-pane][data-phase=open]" },
      ] : OPEN_APP),
      ...layout,
      { kind: "wait", ms: 700 },
    ],
  })),
  // S7r2: the app joined its live session ("Live"), or the session refused it ("full", "busy").
  ...["live", "full", "busy"].map((realtime) => ({
    id: `webxdc-room-realtime-${realtime}`, world: "default", route: TOKYO_ROOM_ROUTE, params: { realtime }, steps: [
      ...SHOW_ROOM,
      { kind: "click-target", selector: "[data-scope=webxdc-room][data-part=start] button" },
      { kind: "wait-for", selector: "[data-scope=webxdc-pane][data-part=live]" },
      { kind: "wait", ms: 400 },
    ],
  })),
  { id: "webxdc-room-update", world: "default", route: TOKYO_ROOM_ROUTE, steps: [
    ...SHOW_ROOM,
    click("button", "webxdc.roomUpdate"),
    { kind: "wait-for", selector: "[data-scope=webxdc-add][data-part=choices]" },
    { kind: "wait", ms: 400 },
  ] },
  { id: "webxdc-room-replace", world: "default", route: TOKYO_ROOM_ROUTE, steps: [
    ...SHOW_ROOM,
    click("button", "webxdc.roomReplace"),
    { kind: "wait", ms: 600 },
  ] },
  { id: "webxdc-room-info", world: "default", route: TOKYO_ROOM_ROUTE, steps: [
    ...SHOW_ROOM,
    { kind: "click-target", selector: "[data-scope=webxdc-room][data-part=start] button" },
    { kind: "wait-for", selector: "[data-scope=webxdc-pane][data-phase=open]" },
    click("button", "webxdc.paneInfo"),
    { kind: "wait", ms: 500 },
  ] },
  // S5 leftovers: Add app and App info for a channel's app.
  { id: "webxdc-add-channel", world: "default", route: TOKYO_GENERAL_ROUTE, steps: [
    ...SHOW_CARDS,
    { kind: "click-target", selector: "[data-scope=composer][data-part=leading] button" },
    click("menuitem", "webxdc.addApp"),
    { kind: "wait-for", selector: "[data-scope=webxdc-add][data-part=choices]" },
    { kind: "wait", ms: 400 },
  ] },
  { id: "webxdc-info-channel", world: "default", route: TOKYO_GENERAL_ROUTE, steps: [
    ...OPEN_APP,
    click("button", "webxdc.paneInfo"),
    { kind: "wait", ms: 500 },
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
