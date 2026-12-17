// Messages and desktop Workspaces preview catalogue. Fixture-only entry points.

import { accountId, channelId, spaceId } from "../ids.mjs";
import { HISTORY_PEER } from "../timeline-history-backend.mjs";

const aiko = `/messages/classic/${accountId("aiko")}`;
const elif = `/messages/classic/${accountId("elif")}`;
const tokyoGeneral = `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`;
const crossingShot = '[data-scope="space-attachment"][data-part="root"]:has([aria-label*="izakaya-menu"])';
const forwardedRow = '[data-scope="message-row"][data-part="row"]:has([data-marker="forwarded"])';
const textRow = '[data-scope="message-row"][data-part="row"]:has-text("booking it for 7?")';

const inboxNames = {
  friendRequest: "Aiko Tanaka", buddyPicked: "Aiko Tanaka",
  spaceInvite: "\u015eule \u0130rem Y\u0131lmaz \u00d6zt\u00fcrk ve Tasar\u0131m Toplulu\u011fu",
};
const inboxOpen = [
  { kind: "seed-inbox", variant: "layout" },
  { kind: "click-target", selector: "[data-inbox-bell]" },
];
const inboxMenu = [
  { kind: "context-menu", selector: '[data-inbox-kind="buddyPicked"]' },
  { kind: "wait-for", selector: '[role="menu"]' },
  { kind: "click", role: "menuitem", nameKey: "inbox.read" },
  { kind: "wait", ms: 250 },
  { kind: "context-menu", selector: '[data-inbox-kind="buddyPicked"]', keyboard: true },
  { kind: "wait-for", selector: '[role="menu"]' },
  { kind: "click", role: "menuitem", nameKey: "inbox.markUnread" },
  { kind: "wait", ms: 250 },
];

export const MESSAGES_SCENARIOS = [
  { id: "timeline-history-dm", world: "default", route: `/messages/classic/${HISTORY_PEER}`,
    steps: [{ kind: "timeline-history", timeline: "dm" }] },
  { id: "timeline-history-space", world: "default", route: tokyoGeneral,
    steps: [{ kind: "timeline-history", timeline: "space" }] },
  {
    id: "message-invite-load-preview",
    world: "message-body",
    steps: [
      { kind: "scroll-target", selector: '[data-scope="messages-invite"][data-tone="plain"]' },
      { kind: "wait", ms: 600 },
    ],
  },
  {
    id: "message-invite-loaded",
    world: "message-body",
    steps: [
      { kind: "scroll-target", selector: '[data-scope="message-group"]:has-text("A private one:")' },
      { kind: "click-target", selector: '[data-scope="messages-invite"][data-tone="plain"] button' },
      { kind: "wait-for", selector: '[data-scope="messages-invite"][data-tone="open"]' },
      { kind: "wait", ms: 400 },
    ],
  },
  // S7: the join history line on the invitation card and in the join preview.
  {
    id: "join-history-card",
    world: "message-body",
    steps: [
      { kind: "scroll-target", selector: '[data-scope="message-group"]:has-text("A private one:")' },
      { kind: "wait-for", selector: '[data-scope="messages-invite"][data-tone="plain"]' },
      { kind: "wait", ms: 400 },
    ],
  },
  {
    id: "join-history-card-window",
    world: "message-body",
    steps: [
      { kind: "scroll-target", selector: '[data-scope="message-group"]:has-text("With a window:")' },
      { kind: "wait-for", selector: '[data-scope="messages-invite"][data-tone="open"]' },
      { kind: "wait", ms: 400 },
    ],
  },
  {
    id: "join-history-card-from-grant",
    world: "message-body",
    steps: [
      { kind: "scroll-target", selector: '[data-scope="message-group"]:has-text("From the join on:")' },
      { kind: "wait-for", selector: '[data-scope="messages-invite"][data-tone="open"]' },
      { kind: "wait", ms: 400 },
    ],
  },
  {
    id: "join-history-dialog",
    world: "default",
    route: "/spaces",
    steps: [
      {
        kind: "open-intent",
        url: "yappers://spaces/join?link=yapinvite1%3AOPENkamakuratrip0001AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
      },
      { kind: "wait-for", selector: '[data-scope="space-join"][data-part="preview-copy"] strong' },
      // Segments on a wide stage, one select on a narrow one.
      { kind: "wait-for", selector: '[data-scope="space-join"] :is([data-scope="segmented"], [data-scope="select"])' },
      { kind: "wait", ms: 400 },
    ],
  },
  {
    id: "join-history-dialog-from-grant",
    world: "default",
    route: "/spaces",
    steps: [
      {
        kind: "open-intent",
        url: "yappers://spaces/join?link=yapinvite1%3AOPENFROMGRANTkamakuratrip0008HHHH",
      },
      { kind: "wait-for", selector: '[data-scope="space-join"][data-part="preview-copy"] strong' },
      // No history line: the policy holds a joiner from its grant.
      { kind: "wait", ms: 400 },
    ],
  },
  { id: "notifications-layout", world: "default", route: "/spaces", steps: [
    ...inboxOpen, ...inboxMenu,
    { kind: "hover-target", selector: "[data-inbox-item]" },
    { kind: "assert-inbox", names: inboxNames },
  ] },
  { id: "notifications-layout-lower", world: "default", route: "/spaces", steps: [
    ...inboxOpen,
    { kind: "scroll-inbox", fraction: 1 },
    { kind: "hover-target", selector: '[data-inbox-kind="spaceInvite"]' },
    { kind: "assert-inbox", names: inboxNames },
  ] },
  { id: "notifications-layout-read", world: "default", route: "/spaces", steps: [
    ...inboxOpen,
    { kind: "scroll-inbox", fraction: 1 },
    { kind: "hover-target", selector: '[data-inbox-item="fixture:read-mention"]' },
    { kind: "assert-inbox", names: inboxNames, readElsewhere: true },
  ] },
  { id: "notifications-ios-invites", world: "default", route: "/settings/notifications", steps: [{ kind: "seed-inbox", variant: "ios-invites" }] },
  { id: "backup-buddy-trusted", world: "default", route: "/people", steps: [{ kind: "seed-inbox", variant: "buddy-trusted" }] },
  { id: "backup-buddy-mutual", world: "default", route: "/people", steps: [{ kind: "seed-inbox", variant: "buddy-mutual" }] },
  { id: "notifications-resolved", world: "default", route: "/spaces", steps: [{ kind: "seed-inbox", variant: "resolved" }, { kind: "click-target", selector: "[data-inbox-bell]" }, { kind: "scroll-inbox", fraction: 1 }] },
  { id: "backup-first-friend", world: "default", route: "/people", steps: [{ kind: "seed-inbox", variant: "nudge" }, { kind: "wait", ms: 500 }] },
  { id: "backup-buddy-add", world: "default", route: "/people", steps: [{ kind: "seed-inbox", variant: "buddy-off" }, { kind: "click-target", selector: '[data-scope="dialog"][data-part="footer"] button[data-variant="primary"]' }, { kind: "wait-for", selector: '[data-backup-buddy-state="mutual"]' }] },
  { id: "backup-buddy-password", world: "default", route: "/people", steps: [{ kind: "seed-inbox", variant: "buddy-password" }, { kind: "click-target", selector: '[data-scope="dialog"][data-part="footer"] button[data-variant="primary"]' }, { kind: "wait-for", selector: 'input[autocomplete="current-password"]' }] },
  { id: "notifications-centre", world: "default", route: "/spaces", steps: [{ kind: "seed-inbox", variant: "busy" }, { kind: "click-target", selector: "[data-inbox-bell]" }] },
  { id: "notifications-empty", world: "empty", route: "/spaces", steps: [{ kind: "seed-inbox", variant: "empty" }, { kind: "click-target", selector: "[data-inbox-bell]" }] },
  { id: "notifications-history", world: "default", route: "/spaces", steps: [{ kind: "seed-inbox", variant: "busy" }, { kind: "click-target", selector: "[data-inbox-bell]" }, { kind: "scroll-inbox", fraction: 1 }] },
  { id: "notifications-long", world: "default", route: "/spaces", steps: [{ kind: "seed-inbox", variant: "long" }, { kind: "click-target", selector: "[data-inbox-bell]" }, { kind: "scroll-inbox", fraction: 0.5 }] },
  { id: "backup-buddy-off", world: "default", route: "/people", steps: [{ kind: "seed-inbox", variant: "buddy-off" }] },
  { id: "backup-buddy-verified", world: "default", route: "/people", steps: [{ kind: "seed-inbox", variant: "buddy-verified" }] },
  { id: "backup-profile-note", world: "default", route: "/people", steps: [{ kind: "seed-inbox", variant: "profile-note" }, { kind: "scroll-target", selector: ".backup-buddy-link" }] },
  { id: "notifications-history-share", world: "default", route: "/spaces", steps: [
    { kind: "seed-inbox", variant: "history-share" },
    { kind: "click-target", selector: "[data-inbox-bell]" },
    { kind: "wait", ms: 300 },
  ] },
  { id: "notifications-settings", world: "default", route: "/settings/notifications" },
  { id: "notifications-diagnostics", world: "default", route: "/settings/diagnostics" },
  {
    id: "diagnostics-transfers",
    world: "default",
    route: "/settings/diagnostics",
    steps: [
      { kind: "wait-for", selector: '[data-part="transfers"]' },
      { kind: "scroll-target", selector: '[data-part="transfers"]' },
      { kind: "wait", ms: 600 },
    ],
  },
  { id: "notifications-delivery", world: "default", route: "/settings/diagnostics/delivery" },
  { id: "mobile-group-invite-controls", world: "default", route: "/messages", steps: [
    { kind: "seed-group-controls" },
    { kind: "click-target", selector: '[data-chat-identity]' },
    { kind: "click-target", selector: '[data-group-card="link"]' },
    { kind: "wait-for", selector: '[role="spinbutton"]' },
    { kind: "scroll-target", selector: '[role="spinbutton"]' },
  ] },
  { id: "workspaces-custom-search", world: "voice-connected", route: "/workspaces", steps: [
    { kind: "click-target", selector: '[data-workspace-tool="search"]' },
    { kind: "wait-for", selector: '.workspace-window-search input' },
  ] },
  { id: "mobile-group-form", world: "default", route: "/messages", steps: [
    { kind: "click-target", selector: '.mobile-header-tools button[aria-haspopup="menu"]' },
    { kind: "click-target", selector: '[data-mobile-menu-row="group"]' },
    { kind: "wait-for", selector: '.group-create-people' },
    { kind: "click-target", selector: '[data-scope="dialog"][data-part="footer"] button[data-variant="primary"]' },
    { kind: "wait-for", selector: '[data-scope="dialog"] textarea' },
  ] },
  { id: "mobile-emoji", world: "default", route: aiko, steps: [
    { kind: "click", role: "button", nameKey: "composer.emojiButton" },
    { kind: "wait-for", selector: '.mobile-emoji-sheet [data-scope="emoji-picker"][data-state="ready"]' },
  ] },
  { id: "mobile-emoji-empty-recents", world: "default", route: aiko, steps: [
    { kind: "click", role: "button", nameKey: "composer.emojiButton" },
    { kind: "wait-for", selector: '.mobile-emoji-sheet [data-scope="emoji-picker"][data-state="ready"]' },
    { kind: "click", role: "button", nameKey: "composer.emojiRecent" },
  ] },
  // #173: the Locked chats toggle (a locked Aiko has moved out of the list), the gate's password
  // dialog, the Locked view and its settings, in every look.
  { id: "chat-lock-list", world: "default", route: "/messages", steps: [{ kind: "wait", ms: 900 }] },
  { id: "chat-lock-gate", world: "default", route: "/messages", steps: [
    { kind: "wait", ms: 900 },
    { kind: "click-target", selector: "[data-chat-lock-toggle]" },
    { kind: "wait-for", selector: 'input[autocomplete="current-password"]' },
  ] },
  { id: "chat-lock-view", world: "default", route: "/messages", steps: [
    { kind: "wait", ms: 900 },
    { kind: "click-target", selector: "[data-chat-lock-toggle]" },
    { kind: "wait-for", selector: "[data-chat-lock-close]" },
    { kind: "wait", ms: 400 },
  ] },
  { id: "chat-lock-settings", world: "default", route: "/messages", steps: [
    { kind: "wait", ms: 900 },
    { kind: "click-target", selector: "[data-chat-lock-toggle]" },
    { kind: "wait-for", selector: "[data-chat-lock-settings]" },
    { kind: "click-target", selector: "[data-chat-lock-settings]" },
    { kind: "wait-for", selector: ".chat-lock-settings" },
  ] },
  // #173 B4: a locked chat's own route, with the session closed, raises the gate surface.
  { id: "chat-lock-chat-gate", world: "default", route: aiko, steps: [{ kind: "wait", ms: 900 }] },
  { id: "chat-lock-hidden", world: "default", route: "/messages", steps: [
    { kind: "wait", ms: 900 },
    // Desktop has the field in the list; the phone opens it from the search icon first.
    { kind: "click-target", selector: '[data-mobile-action="search"], input[type="search"]' },
    { kind: "wait-for", selector: 'input[type="search"]' },
    { kind: "fill", selector: 'input[type="search"]', value: "kilit-1234" },
    { kind: "key", key: "Enter" },
    { kind: "wait-for", selector: "[data-chat-lock-close]" },
  ] },
  { id: "messages-chooser", world: "default", route: "/messages" },
  { id: "messages-no-friends", world: "empty", route: "/messages" },
  { id: "messages-classic", world: "default", route: aiko },
  { id: "messages-classic-loading", world: "loading", route: aiko },
  { id: "messages-classic-offline", world: "offline", route: aiko },
  { id: "messages-classic-update-required", world: "dm-update-required", route: aiko },
  // #182: the requester dialog's six steps, the friend's card, the drawer row and the info line.
  ...["choose", "waiting", "getting", "done", "ended", "no-answer"].map((state) => ({
    id: `history-share-dialog-${state}`,
    world: "default",
    route: aiko,
  })),
  { id: "history-share-approval", world: "default", route: aiko },
  { id: "history-share-approval-sending", world: "default", route: aiko },
  { id: "history-share-approval-sent", world: "default", route: aiko },
  { id: "history-share-drawer", world: "default", route: aiko },
  {
    id: "history-share-message-info",
    world: "default",
    route: aiko,
    steps: [
      { kind: "wait-for", selector: '[data-archive-seq="1"]' },
      { kind: "dispatch-context-menu", selector: '[data-archive-seq="1"]' },
      { kind: "wait-for", selector: '[role="menu"]' },
      { kind: "click-target", selector: '[data-menu-row][id$="-row-info"]' },
      { kind: "wait", ms: 400 },
    ],
  },

  // Own DMs that came back from a friend's copy after a restore: the "(restored from ...)" marker.
  { id: "messages-classic-restored", world: "dm-restored", route: elif },

  // P-MULTI-DEVICE-DM, D4: the (edited) marker, an own DM edited in place, and the delete question.
  { id: "messages-classic-edited", world: "dm-edited", route: aiko },
  {
    id: "messages-classic-edit-in-place",
    world: "dm-edited",
    route: aiko,
    steps: [
      { kind: "click", role: "button", nameKey: "messages.editMessage" },
      { kind: "wait", ms: 400 },
    ],
  },
  {
    id: "messages-classic-delete-dialog",
    world: "dm-edited",
    route: aiko,
    steps: [
      { kind: "click", role: "button", nameKey: "messages.deleteMessage" },
      { kind: "wait", ms: 600 },
    ],
  },
  {
    id: "workspaces-appearance",
    world: "default",
    route: "/workspaces",
    steps: [
      { kind: "context-menu", selector: '[data-workspace-grip="window-2"]' },
      { kind: "wait-for", selector: '[role="menu"]' },
      { kind: "click", role: "menuitem", nameKey: "messages.appearanceOpen" },
      { kind: "wait", ms: 600 },
    ],
  },
  {
    id: "messages-clear-dialog",
    world: "default",
    route: aiko,
    steps: [
      { kind: "click", role: "button", nameKey: "messages.clearThisDeviceEllipsis" },
      { kind: "wait", ms: 600 },
    ],
  },
  {
    id: "messages-block-dialog",
    world: "default",
    route: aiko,
    steps: [
      { kind: "click", role: "button", nameKey: "messages.blockEllipsis" },
      { kind: "wait", ms: 600 },
    ],
  },
  { id: "workspaces-empty", world: "default", route: "/workspaces" },
  { id: "workspaces-one", world: "voice-connected", route: "/workspaces" },
  { id: "workspaces-two", world: "voice-connected", route: "/workspaces" },
  { id: "workspaces-three", world: "voice-connected", route: "/workspaces" },
  { id: "workspaces-dock-many", world: "dock-many", route: "/workspaces" },
  { id: "desktop-dock-empty", world: "empty", route: "/spaces" },
  { id: "desktop-dock-hover", world: "voice-connected", route: "/workspaces", steps: [
    { kind: "hover-target", selector: '[data-switcher-item="create"]' },
  ] },
  { id: "workspaces-six-channels", world: "default", route: "/workspaces" },
  // The voice room joined and empty, and two tool windows (0.0.1 test #30, #50).
  { id: "workspaces-voice", world: "voice-connected", route: "/workspaces" },
  { id: "settings-workspaces", world: "default", route: "/settings/workspaces" },
  // Forwarding: a text message's menu with Forward, the picker, a file's menu in the chat and in
  // the viewer, and the "Forwarded" label.
  {
    id: "forward-message-menu",
    world: "default",
    route: tokyoGeneral,
    steps: [
      { kind: "context-menu", selector: textRow },
      { kind: "wait-for", selector: '[role="menu"]' },
      { kind: "wait", ms: 400 },
    ],
  },
  {
    id: "forward-picker",
    world: "default",
    route: tokyoGeneral,
    steps: [
      { kind: "context-menu", selector: textRow },
      { kind: "wait-for", selector: '[role="menu"]' },
      { kind: "click", role: "menuitem", nameKey: "forward.forward" },
      { kind: "wait-for", selector: '[data-scope="forward-picker"][data-part="root"]' },
      { kind: "wait", ms: 900 },
    ],
  },
  {
    id: "forward-attachment-menu",
    world: "default",
    route: tokyoGeneral,
    steps: [
      // The timeline settles (pictures load, the view keeps its place) before the press: a scroll
      // during a long press cancels it, as on a phone.
      { kind: "scroll-target", selector: crossingShot },
      { kind: "wait", ms: 3000 },
      { kind: "context-menu", selector: `${crossingShot} [data-part="open"]` },
      { kind: "wait-for", selector: '[role="menu"]' },
      { kind: "wait", ms: 400 },
    ],
  },
  {
    id: "forward-viewer-menu",
    world: "default",
    route: tokyoGeneral,
    steps: [
      { kind: "click-target", selector: `${crossingShot} [data-part="open"]` },
      { kind: "wait-for", selector: '[data-scope="viewer"][data-part="menu-target"]' },
      { kind: "wait", ms: 600 },
      { kind: "context-menu", selector: '[data-scope="viewer"][data-part="menu-target"] img' },
      { kind: "wait-for", selector: '[role="menu"]' },
      { kind: "wait", ms: 400 },
    ],
  },
  {
    id: "forwarded-label-dm",
    world: "default",
    route: `/messages/classic/${accountId("kenji")}`,
    steps: [
      { kind: "wait-for", selector: '[data-marker="forwarded"]' },
      { kind: "context-menu", selector: '[data-scope="space-attachment"][data-part="root"]:has([aria-label*="layout-24deb4"])' },
      { kind: "wait-for", selector: '[role="menu"]' },
      { kind: "wait", ms: 400 },
    ],
  },
  {
    id: "forwarded-label",
    world: "default",
    route: tokyoGeneral,
    steps: [
      { kind: "scroll-target", selector: forwardedRow },
      { kind: "wait", ms: 600 },
    ],
  },
];
