// P3's scenario catalogue (hub-rebuild-plan.md 6.3). P0's first version,
// built against today's Spaces UI (`features/scopedSpaces/*`); P3 extends
// this to the full list (search, attachments, edit and delete, the pending
// divider, and so on) once it rebuilds these screens.

import { accountId, channelId, spaceId } from "../ids.mjs";

const OPEN_CREATE_CHANNEL = [
  { kind: "click-target", selector: '[data-scope="channel-list"] [data-part="category-tool"] button' },
  { kind: "wait", ms: 500 },
  { kind: "wait-for", selector: '[data-scope="create-channel"][data-part="kinds"]' },
];

const CREATE_APP_ROOM = [
  ...OPEN_CREATE_CHANNEL,
  { kind: "click-target", selector: '[data-scope="create-channel"] input[value="app"]' },
  { kind: "wait", ms: 400 },
  { kind: "wait-for", selector: '[data-scope="webxdc-add"][data-part="picker"]' },
  { kind: "wait-for", selector: '[data-scope="webxdc-add"][data-part="app"]' },
  { kind: "wait", ms: 300 },
];

export const SPACES_SCENARIOS = [
  { id: "space-context-menu", world: "default", route: "/spaces", steps: [
    { kind: "context-menu", selector: `[data-space-id="${spaceId("tokyo")}"] [data-part="space-link"]` },
    { kind: "wait-for", selector: '[role="menu"]' },
  ] },
  { id: "space-context-menu-read", world: "default", route: "/spaces", steps: [
    { kind: "context-menu", selector: `[data-space-id="${spaceId("night-owls")}"] [data-part="space-link"]` },
    { kind: "wait-for", selector: '[role="menu"]' },
  ] },
  { id: "space-context-menu-marked", world: "default", route: "/spaces", steps: [
    { kind: "context-menu", selector: `[data-space-id="${spaceId("tokyo")}"] [data-part="space-link"]` },
    { kind: "wait-for", selector: '[role="menu"]' },
    { kind: "click", role: "menuitem", nameKey: "scopedSpaces.markAllRead" },
    { kind: "wait", ms: 800 },
  ] },
  { id: "space-context-menu-mobile", world: "default", route: "/spaces", steps: [
    { kind: "context-menu", selector: `[data-space-id="${spaceId("tokyo")}"] .mobile-list-row` },
    { kind: "wait-for", selector: '[role="menu"]' },
  ] },
  { id: "desktop-navigation-menu", world: "voice-connected", route: "/spaces", steps: [
    { kind: "click-target", selector: '[data-destination="overflow"] button' },
    { kind: "wait-for", selector: '[role="menu"]' },
  ] },
  { id: "desktop-spaces-menu", world: "voice-connected", route: "/spaces", steps: [
    { kind: "click-target", selector: '.shell-spaces-menu' },
    { kind: "wait-for", selector: '[role="menu"]' },
  ] },
  { id: "mobile-space-create-menu", world: "default", route: "/spaces", steps: [
    { kind: "click-target", selector: '[data-mobile-action="space-actions"]' },
    { kind: "wait-for", selector: '[data-mobile-menu-row="create"]' },
  ] },
  { id: "mobile-space-sort-menu", world: "default", route: "/spaces", steps: [
    { kind: "click-target", selector: '[data-mobile-action="space-sort"]' },
    { kind: "wait-for", selector: '[role="menuitemradio"]' },
  ] },
  { id: "spaces-none", world: "empty", route: "/spaces" },
  { id: "spaces-pick", world: "default", route: "/spaces" },
  {
    id: "spaces-select-channel",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}`,
  },
  // #197: the cover's relay popover with one connected, one connecting and one untrusted
  // relay, opened the way a tap does.
  {
    id: "space-relays-live",
    world: "default",
    route: `/spaces/${spaceId("night-owls")}`,
    steps: [
      { kind: "wait-for", selector: ".space-cover-relays" },
      { kind: "click-target", selector: ".space-cover-relays" },
      { kind: "wait-for", selector: '[data-space-relay-status="connected"]' },
    ],
  },
  // The phone keeps the cover in its left drawer; a tap opens the drawer first, then the
  // relay key, as a person does.
  {
    id: "space-relays-live-phone",
    world: "default",
    route: `/spaces/${spaceId("night-owls")}`,
    steps: [
      { kind: "click-target", selector: '[data-mobile-action="left"]' },
      { kind: "wait-for", selector: ".space-cover-relays" },
      { kind: "click-target", selector: ".space-cover-relays" },
      { kind: "wait-for", selector: '[data-space-relay-status="connected"]' },
    ],
  },
  // #170: Space settings with the waker switch beside the mirror, on desktop
  // and through the phone's left drawer.
  {
    id: "space-settings-waker",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}`,
    steps: [
      { kind: "click-target", selector: '[data-scope="space-nav"] button[aria-haspopup="menu"]' },
      { kind: "wait-for", selector: '[role="menu"]' },
      { kind: "click", role: "menuitem", nameKey: "scopedSpaces.spaceSettings" },
      { kind: "wait-for", selector: '[data-space-settings]' },
    ],
  },
  {
    id: "space-settings-waker-phone",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}`,
    steps: [
      { kind: "click-target", selector: '[data-mobile-action="left"]' },
      { kind: "wait-for", selector: '[data-scope="space-nav"] button[aria-haspopup="menu"]' },
      { kind: "click-target", selector: '[data-scope="space-nav"] button[aria-haspopup="menu"]' },
      { kind: "wait-for", selector: '[role="menu"]' },
      { kind: "click", role: "menuitem", nameKey: "scopedSpaces.spaceSettings" },
      { kind: "wait-for", selector: '[data-space-settings]' },
    ],
  },
  {
    id: "space-settings-template",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}`,
    steps: [
      { kind: "click-target", selector: '[data-scope="space-nav"] button[aria-haspopup="menu"]' },
      { kind: "wait-for", selector: '[role="menu"]' },
      { kind: "click", role: "menuitem", nameKey: "scopedSpaces.spaceSettings" },
      { kind: "wait-for", selector: '[data-space-settings]' },
      { kind: "click", role: "button", nameKey: "spaceTemplates.saveRow" },
      { kind: "wait-for", selector: '[data-scope="space-template"][data-part="save"]' },
      { kind: "wait", ms: 700 },
    ],
  },
  {
    id: "space-settings-template-phone",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}`,
    steps: [
      { kind: "click-target", selector: '[data-mobile-action="left"]' },
      { kind: "wait-for", selector: '[data-scope="space-nav"] button[aria-haspopup="menu"]' },
      { kind: "click-target", selector: '[data-scope="space-nav"] button[aria-haspopup="menu"]' },
      { kind: "wait-for", selector: '[role="menu"]' },
      { kind: "click", role: "menuitem", nameKey: "scopedSpaces.spaceSettings" },
      { kind: "wait-for", selector: '[data-space-settings]' },
      { kind: "click", role: "button", nameKey: "spaceTemplates.saveRow" },
      { kind: "wait-for", selector: '[data-scope="space-template"][data-part="save"]' },
      { kind: "wait", ms: 700 },
    ],
  },
  {
    id: "spaces-text",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
  },
  // The channel search's in-place field: open after its expansion, then dismissed by a press
  // outside it (the old field stayed open until Escape).
  {
    id: "spaces-channel-search",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
    steps: [
      { kind: "click-target", selector: '[data-scope="space-search-field"][data-part="trigger"]' },
      { kind: "wait-for", selector: '[data-scope="space-search-field"][data-part="field"] input' },
      { kind: "wait", ms: 260 },
    ],
  },
  {
    id: "spaces-channel-search-dismissed",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
    steps: [
      { kind: "click-target", selector: '[data-scope="space-search-field"][data-part="trigger"]' },
      { kind: "wait-for", selector: '[data-scope="space-search-field"][data-part="field"] input' },
      { kind: "wait", ms: 260 },
      { kind: "click-target", selector: '[data-scope="channel-header"][data-part="title"]' },
      { kind: "wait-for", selector: '[data-scope="space-search-field"][data-part="trigger"]' },
    ],
  },
  // SEC-1: a non-manager's channel read carries the removed-member notice.
  {
    id: "spaces-removed-member",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "trip-planning")}`,
  },
  // SPC-02: a restarted device reads the channel before its first exchange in the Space, so the
  // backend refuses with the catching-up code for 15 s and then answers the messages.
  {
    id: "spc02-catching-up",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
    params: { catchingUp: "15000" },
    steps: [{ kind: "wait-for", selector: '[data-part="catching-up"]' }],
  },
  // The channel header's side panels, opened as a reader would. At docked widths Members is the
  // default panel, so `spaces-text` shows it; `spaces-text-members` opens it where it starts
  // closed (the drawer and the phone).
  {
    id: "spaces-text-pins",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
    steps: [
      { kind: "click", role: "button", nameKey: "scopedSpaces.pinnedMessages" },
      { kind: "wait", ms: 600 },
    ],
  },
  {
    id: "spaces-text-members",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
    steps: [
      { kind: "click", role: "button", nameKey: "scopedSpaces.members" },
      { kind: "wait", ms: 600 },
    ],
  },
  // The same channel with the side column closed, for shots of the room header's one control.
  {
    id: "spaces-text-members-closed",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
    steps: [
      { kind: "ensure-context-closed" },
      { kind: "wait", ms: 600 },
    ],
  },
  // Entering a Space channel from a page with a download: the title bar's search, downloads and
  // window controls keep their positions while the shell's side-panel toggle fades in place.
  {
    id: "space-slot-after-download",
    world: "default",
    route: "/home",
    steps: [
      { kind: "seed-inbox", variant: "download" },
      { kind: "wait", ms: 500 },
      { kind: "navigate", route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}` },
      { kind: "wait", ms: 1200 },
    ],
  },
  {
    id: "space-member-profile-offline",
    world: "link-map-mixed",
    params: { profile: accountId("noah"), profileSpace: spaceId("tokyo") },
    steps: [{ kind: "wait-for", selector: "[data-person-profile]" }],
  },
  {
    id: "space-member-profile-online",
    world: "default",
    params: { profile: accountId("noah"), profileSpace: spaceId("tokyo") },
    steps: [{ kind: "wait-for", selector: "[data-person-profile]" }],
  },
  {
    id: "space-member-profile-offline-mobile",
    world: "link-map-mixed",
    params: { profile: accountId("noah"), profileSpace: spaceId("tokyo") },
    steps: [{ kind: "wait-for", selector: "[data-person-profile]" }],
  },
  {
    id: "composer-focus-panel",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
    steps: [
      { kind: "wait-for", selector: '[data-scope="space-members"][data-part="row"]' },
      { kind: "click-target", selector: '[data-scope="space-composer"] textarea' },
      { kind: "wait", ms: 300 },
    ],
  },
  {
    id: "composer-focus-profile",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
    steps: [
      { kind: "wait-for", selector: '[data-scope="message-group"][data-part="author"]' },
      { kind: "click-named", role: "button", name: "Sofia Rossi" },
      { kind: "wait-for", selector: "[data-person-profile]" },
      { kind: "click-target", selector: '[data-scope="space-composer"] textarea' },
      { kind: "wait", ms: 300 },
    ],
  },
  {
    id: "composer-long-draft",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
    steps: [
      { kind: "wait-for", selector: '[data-scope="space-composer"] textarea' },
      { kind: "fill", selector: '[data-scope="space-composer"] textarea', value: "\u{1f600}".repeat(4_000) },
      { kind: "wait", ms: 500 },
    ],
  },
  {
    id: "attachment-wait-paused",
    world: "message-body",
    params: { attachmentWait: "paused", attachmentFile: "ferry-timetable-2026.pdf" },
    steps: [
      { kind: "scroll-target", selector: '[data-scope="space-attachment"]:has-text("ferry-timetable-2026.pdf")' },
      { kind: "wait", ms: 600 },
    ],
  },
  {
    id: "attachment-wait-retrying",
    world: "message-body",
    params: { attachmentWait: "retrying", attachmentFile: "ferry-timetable-2026.pdf" },
    steps: [
      { kind: "scroll-target", selector: '[data-scope="space-attachment"]:has-text("ferry-timetable-2026.pdf")' },
      { kind: "wait", ms: 600 },
    ],
  },
  {
    id: "attachment-wait-retried",
    world: "message-body",
    params: { attachmentWait: "paused", attachmentFile: "ferry-timetable-2026.pdf" },
    steps: [
      { kind: "scroll-target", selector: '[data-scope="space-attachment"]:has-text("ferry-timetable-2026.pdf")' },
      { kind: "click-target", selector: '[data-scope="space-attachment"]:has-text("ferry-timetable-2026.pdf") [data-scope="button"]' },
      { kind: "wait-for", selector: '[data-scope="space-attachment"][data-attachment-retrying]' },
      { kind: "wait", ms: 600 },
    ],
  },
  {
    id: "attachment-wait-audio",
    world: "message-body",
    params: { attachmentWait: "paused", attachmentFile: "ferry-horn.mp3" },
    steps: [
      { kind: "scroll-target", selector: '[data-scope="space-attachment"]:has-text("ferry-horn.mp3")' },
      { kind: "wait", ms: 600 },
    ],
  },
  {
    id: "spaces-text-shared",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
    steps: [
      { kind: "click", role: "button", nameKey: "sharedContent.open" },
      { kind: "wait", ms: 600 },
    ],
  },
  {
    id: "spaces-text-long",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
  },
  {
    id: "spaces-text-loading",
    world: "loading",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
  },
  {
    id: "spaces-text-several-typing",
    world: "space-several-typing",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
  },
  {
    id: "spaces-text-error",
    world: "error",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
  },
  { id: "spaces-create-space", world: "default", route: "/spaces" },
  // yapp-room (2026-11-29): Create channel with App room chosen, before and after a Yapp is picked.
  {
    id: "space-create-channel",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}`,
    steps: OPEN_CREATE_CHANNEL,
  },
  {
    id: "space-create-app-room",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}`,
    steps: CREATE_APP_ROOM,
  },
  {
    id: "space-create-app-room-picked",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}`,
    steps: [
      ...CREATE_APP_ROOM,
      { kind: "click-target", selector: '[data-scope="webxdc-add"][data-part="app"]' },
      { kind: "wait-for", selector: '[data-scope="webxdc-add"][data-part="picked"]' },
      { kind: "wait", ms: 500 },
    ],
  },
  // The picker in full, for narrow screens where the dialog scrolls: the catalog and the file
  // column in one frame.
  {
    id: "space-create-app-room-picker",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}`,
    steps: [
      ...CREATE_APP_ROOM,
      { kind: "scroll-target", selector: '[data-scope="webxdc-add"][data-part="drop"]' },
      { kind: "wait", ms: 400 },
    ],
  },
  {
    id: "space-create-app-room-picked-picker",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}`,
    steps: [
      ...CREATE_APP_ROOM,
      { kind: "click-target", selector: '[data-scope="webxdc-add"][data-part="app"]' },
      { kind: "wait-for", selector: '[data-scope="webxdc-add"][data-part="picked"]' },
      { kind: "scroll-target", selector: '[data-scope="webxdc-add"][data-part="drop"]' },
      { kind: "wait", ms: 400 },
    ],
  },
  {
    id: "spaces-no-channels",
    world: "new-space",
    route: `/spaces/${spaceId("sunday-hikes")}`,
  },
  // The invite dialog's two tabs (typography pass, 2026-12-04): friends, and the Space's code and link.
  {
    id: "space-invite-friends",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
    steps: [
      { kind: "click", role: "button", nameKey: "scopedSpaces.invitePeople" },
      { kind: "wait-for", selector: '[data-scope="dialog"][data-part="title"]' },
      { kind: "wait", ms: 600 },
    ],
  },
  {
    id: "space-invite-link",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
    steps: [
      { kind: "click", role: "button", nameKey: "scopedSpaces.invitePeople" },
      { kind: "click", role: "tab", nameKey: "inviteFlow.tabs.link" },
      { kind: "wait", ms: 900 },
    ],
  },
  // The channel list scrolled to the Lounge with its four participants (typography pass,
  // 2026-12-04): the list's row rhythm, category gaps and the voice participant rows.
  {
    id: "channel-list-voice",
    world: "voice-connected",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
    steps: [
      { kind: "wait-for", selector: '[data-scope="voice-participant"][data-part="root"]' },
      { kind: "scroll-target", selector: '[data-scope="voice-participant"][data-part="root"]' },
      { kind: "wait", ms: 600 },
    ],
  },
];
