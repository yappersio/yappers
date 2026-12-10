// P9's scenario catalogue (hub-rebuild-plan.md 6.3). P0's first version,
// built against today's Settings UI (`features/settings/*`); P9 extends
// this to the full list (the appearance section's day/night and
// auto-tuned states, the mailbox custom-route error, and so on) once it
// rebuilds these screens.

import { accountId, channelId, spaceId } from "../ids.mjs";

export const SETTINGS_SCENARIOS = [
  // Owner-approved activity status (2026-11-30): the Settings page and the
  // same world on the three surfaces that show it under a name.
  { id: "settings-activity", world: "activity-status", route: "/settings/activity" },
  // At docked widths Members is the default panel; the phone opens it from the header.
  {
    id: "activity-members",
    world: "activity-status",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
  },
  {
    id: "activity-members-phone",
    world: "activity-status",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
    steps: [
      { kind: "click", role: "button", nameKey: "scopedSpaces.members" },
      { kind: "wait", ms: 600 },
    ],
  },
  {
    id: "activity-dm",
    world: "activity-status",
    route: `/messages/classic/${accountId("kenji")}`,
  },
  {
    id: "activity-profile",
    world: "activity-status",
    route: `/messages/classic/${accountId("kenji")}`,
  },
  {
    id: "activity-profile-phone",
    world: "activity-status",
    route: `/messages/classic/${accountId("kenji")}`,
    steps: [
      { kind: "click-target", selector: "[data-chat-identity]" },
      { kind: "wait", ms: 700 },
    ],
  },
  { id: "mobile-appearance-controls", world: "default", route: "/settings/appearance", steps: [
    { kind: "scroll", role: "region", nameKey: "settings.renderingTitle" },
  ] },
  { id: "mobile-notification-sounds", world: "default", route: "/settings/notifications", steps: [
    { kind: "scroll-target", selector: '[data-scope="slider"][data-part="root"]' },
  ] },
  { id: "settings-downloads", world: "downloads", route: "/settings/contribution",
    steps: [{ kind: "wait", ms: 900 }, { kind: "scroll", role: "region", nameKey: "settings.downloadsTitle" }] },
  { id: "settings-downloads-confirm", world: "downloads", route: "/settings/contribution",
    steps: [{ kind: "wait", ms: 900 }, { kind: "click", role: "button", nameKey: "settings.downloadsRemove" }] },
  { id: "settings-profile", world: "default", route: "/settings/profile" },
  // Every notice of Settings (#134): Privacy with a password and the deadhand triggers on,
  // Notifications and Contribution.
  { id: "settings-privacy-notices", world: "default", route: "/settings/privacy",
    params: { lock: "set", deadhand: "panic,duress,inactivity" } },
  { id: "settings-notifications", world: "default", route: "/settings/notifications" },
  // The same notices on a phone (#134), one card in view each.
  ...[
    ["presence", "presence.settings.groupTitle"],
    ["lock", "lock.settings.groupTitle"],
    ["backup", "settings.accountBackupTitle"],
    ["deadhand", "deadhand.settings.groupTitle"],
  ].map(([part, nameKey]) => ({
    id: `mobile-privacy-${part}`, world: "default", route: "/settings/privacy",
    params: { lock: "set", deadhand: "panic,duress,inactivity" },
    steps: [{ kind: "scroll", role: "region", nameKey }],
  })),
  { id: "settings-contribution", world: "default", route: "/settings/contribution" },
  { id: "settings-storage-screen", world: "default", route: "/settings/storage", steps: [
    { kind: "wait", ms: 500 },
    { kind: "scroll", role: "region", nameKey: "settings.storageFilesTitle" },
  ] },
  { id: "settings-storage-usage", world: "default", route: "/settings/storage", steps: [
    { kind: "wait", ms: 500 },
  ] },
  { id: "settings-storage-yapps", world: "default", route: "/settings/storage", steps: [
    { kind: "wait", ms: 500 },
    { kind: "click", role: "tab", nameKey: "settings.storageYappsTitle" },
    { kind: "wait", ms: 300 },
  ] },
  { id: "settings-storage-yapps-confirm", world: "default", route: "/settings/storage", steps: [
    { kind: "wait", ms: 500 },
    { kind: "click", role: "tab", nameKey: "settings.storageYappsTitle" },
    { kind: "wait", ms: 300 },
    { kind: "click", role: "button", nameKey: "settings.storageYappDeleteAll" },
    { kind: "wait", ms: 400 },
  ] },
  { id: "settings-storage", world: "default", route: "/settings/contribution", steps: [
    { kind: "wait", ms: 400 },
    { kind: "scroll", role: "region", nameKey: "settings.storageTitle" },
  ] },
  { id: "settings-storage-requested", world: "default", route: "/settings/contribution", steps: [
    { kind: "wait", ms: 400 },
    { kind: "click", role: "button", nameKey: "settings.storageFreeUp" },
    { kind: "wait", ms: 400 },
  ] },
  { id: "settings-appearance", world: "default", route: "/settings/appearance" },
  { id: "settings-language", world: "default", route: "/settings/language" },
  { id: "settings-voice", world: "default", route: "/settings/voice" },
  { id: "settings-mailbox", world: "default", route: "/settings/mailbox" },
  { id: "settings-mailbox-signup", world: "mailbox-signup", route: "/settings/mailbox" },
  { id: "settings-mailbox-signup-busy", world: "mailbox-signup-busy", route: "/settings/mailbox" },
  // A community mailbox chosen: the change flow opens with its service filled in and checked.
  {
    id: "settings-mailbox-community",
    world: "default",
    route: "/settings/mailbox",
    steps: [
      { kind: "wait-for", selector: "[data-scope='settings-page'][data-part='row-control'] button" },
      { kind: "click-target", selector: "[data-scope='settings-page'][data-part='row-control'] button" },
      { kind: "wait", ms: 600 },
    ],
  },
  { id: "settings-devices", world: "default", route: "/settings/devices" },
  { id: "settings-about", world: "default", route: "/settings/about" },
  // Settings > Help: the topics closed, then three answers open (one each from Devices, Backup
  // and Spaces) to show the answer text in every look.
  { id: "settings-help", world: "default", route: "/settings/help" },
  { id: "settings-help-open", world: "default", route: "/settings/help", steps: [
    { kind: "click", role: "button", nameKey: "help.topics.devices.entries.wordsDiffer.q" },
    { kind: "click", role: "button", nameKey: "help.topics.backup.entries.replaceEarlier.q" },
    { kind: "click", role: "button", nameKey: "help.topics.spaces.entries.afterRemoval.q" },
    { kind: "scroll", role: "button", nameKey: "help.topics.backup.entries.replaceEarlier.q" },
  ] },
  // The Relays settings with a self-hosted server (custom relays from 2026-10-18): in use, with
  // its pkarr relay; down, its mailbox not answering; and the question when its relays go.
  { id: "settings-network", world: "default", route: "/settings/network" },
  // R7-4: in privacy mode the default relays' line says Space relays need trust.
  { id: "settings-network-privacy", world: "space-relays-privacy", route: "/settings/network" },
  // The community relay list with its first relay ticked: the draft's fields and Save follow.
  {
    id: "settings-network-community",
    world: "default",
    route: "/settings/network",
    steps: [
      { kind: "wait-for", selector: ".hub-scope-checkbox.hub-part-input" },
      { kind: "click-target", selector: ".hub-scope-checkbox.hub-part-label" },
      { kind: "wait", ms: 300 },
    ],
  },
  { id: "settings-network-server", world: "server-in-use", route: "/settings/network" },
  {
    id: "settings-network-server-down",
    world: "server-down",
    route: "/settings/network",
    steps: [{ kind: "wait", ms: 400 }],
  },
  {
    id: "settings-network-drop-server",
    world: "server-in-use",
    route: "/settings/network",
    steps: [
      { kind: "click", role: "radio", nameKey: "network.defaultRelays" },
      { kind: "click", role: "button", nameKey: "network.save" },
      { kind: "wait", ms: 600 },
    ],
  },
];
