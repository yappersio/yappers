// Declarative Space fixtures: who owns and administers each Space, its
// roles, categories, channels (with their access choice, unread count,
// history and voice participants), bans, join policy and pending requests.
// `scoped-state.mjs` turns these into the backend's mutable state.

import {
  FILM_CLUB_MESSAGES,
  HUB_DEV_MESSAGES,
  ISTANBUL_MESSAGES,
  NIGHT_OWLS_MESSAGES,
} from "./other-messages.mjs";
import { TOKYO_MESSAGES } from "./tokyo-messages.mjs";

/** What every member of a Space holds before any role (ascending, as the wire carries it). */
export const DEFAULT_PERMISSIONS = [
  "add_reactions",
  "create_threads",
  "join_voice",
  "send_in_threads",
  "send_message",
  "speak",
  "view_channel",
];

const open = { kind: "open" };

/** `[person, minutesAgo, flags]` voice participants; `via` is how the local device reaches them once it has media there. */
const TOKYO_LOUNGE = [
  ["aiko", 42, { via: "direct" }],
  ["kenji", 38, { muted: true, via: "direct" }],
  ["elif", 25, { muted: true, deafened: true, via: "direct" }],
  ["sofia", 11, { via: "relayed" }],
];

const TOKYO_CREW = {
  key: "tokyo",
  name: "Tokyo Crew",
  relays: ["https://Tokyo-Relay.Example.org", "https://Backup-Relay.Example.org"],
  owner: "aiko",
  admins: ["deniz"],
  // Noah runs as a bot here: its rows, messages and card show the BOT badge.
  bots: ["noah"],
  // Noah is not a friend, so the Space's own signed name is the only one this device has.
  memberNames: { noah: "Noah" },
  botCommands: {
    noah: [
      { name: "roll", description: "Roll a die", options: [
        { name: "sides", description: "How many sides the die has", kind: "integer", required: true, choices: [] },
      ] },
      { name: "ping", description: "Check the bot answers", options: [] },
      { name: "remind", description: "Remind someone later", options: [
        { name: "who", description: "Whom to remind", kind: "user", required: true, choices: [] },
        { name: "when", description: "When", kind: "string", required: true, choices: [
          { name: "In an hour", value: "1h" }, { name: "Tomorrow", value: "1d" },
        ] },
        { name: "note", description: "What about", kind: "string", required: false, choices: [] },
      ] },
    ],
  },
  avatar: { from: "#ff5f6d", to: "#ffc371", glyph: "TC", available: true },
  // The banner across the top of the Space's channel list (fixtures/covers.mjs).
  banner: { from: "#ff5f6d", to: "#3a1c71", accent: "#ffd27a", focalX: 50, focalY: 50 },
  joinPolicy: "approval",
  historyPolicy: "all_retained",
  members: ["aiko", "deniz", "kenji", "elif", "mert", "sofia", "noah"],
  roles: [
    {
      key: "organizer",
      name: "Organizer",
      permissions: ["invite", "kick", "manage_channels", "send_message", "view_channel"],
      members: ["kenji"],
    },
    {
      key: "photographer",
      name: "Photographer",
      permissions: ["send_message", "view_channel"],
      members: ["kenji", "sofia"],
    },
  ],
  bans: ["troll"],
  // The members' signed join links, by maker: Kenji's and Deniz's own, both asking for approval.
  joinLinks: [
    { creator: "kenji", minutes: 2_880, uses: 3 },
    { creator: "deniz", minutes: 600, uses: 1 },
  ],
  // `[person, displayName, minutesAgo, note, link maker]`: a name and a note are the requester's own
  // words; the link, a friendship and shared Spaces are what the approver's records say.
  joinRequests: [
    ["hana", "Hana", 40, "Hi! Kenji from the design meetup told me about this Space.", "kenji"],
    ["ada", "Ada", 75, null, "deniz"],
    ["aiko-new", "Aiko Tanaka", 120, "New phone, same Aiko! Please let me back in."],
    ["riku", null, 190],
  ],
  categories: [
    ["info", "Info"],
    ["chat", "Chat"],
    ["voice", "Voice"],
  ],
  channels: [
    { key: "welcome", category: null, access: open, unread: 0 },
    {
      key: "announcements",
      category: "info",
      access: { kind: "announcement", writers: ["role:organizer"] },
      unread: 1,
      topic: "Trip dates, logistics and important updates only",
    },
    { key: "rules-and-faq", category: "info", access: open, unread: 0 },
    {
      key: "general",
      category: "chat",
      access: open,
      unread: 3,
      topic: "Trip planning, food and everyday chatter for the crew",
      // The cover behind the channel header (fixtures/covers.mjs).
      cover: { from: "#1fa2ff", to: "#a259ff", accent: "#ffe27a", focalX: 70, focalY: 30 },
    },
    {
      key: "trip-planning",
      category: "chat",
      access: open,
      unread: 12,
      // SEC-1: the preview case that shows the removed-member notice.
      removedMemberMayRead: true,
    },
    { key: "food-spots", category: "chat", access: open, unread: 1 },
    { key: "polls-open", category: "chat", access: open, unread: 0 },
    { key: "polls-voted", category: "chat", access: open, unread: 0 },
    { key: "polls-ended", category: "chat", access: open, unread: 0 },
    { key: "polls-counts", category: "chat", access: open, unread: 0 },
    {
      key: "mods",
      category: "chat",
      access: { kind: "private", grantees: ["role:organizer", "member:kenji"] },
      unread: 0,
    },
    { key: "lounge", name: "Lounge", type: "voice", category: "voice", access: open },
    { key: "study-room", name: "Study Room", type: "voice", category: "voice", access: open },
  ],
  messages: TOKYO_MESSAGES,
  voice: { lounge: TOKYO_LOUNGE },
};

const ISTANBUL = {
  key: "istanbul",
  name: "Istanbul",
  owner: "deniz",
  admins: ["elif"],
  avatar: { from: "#e52d27", to: "#b31217", glyph: "IST", available: true },
  joinPolicy: "invite_only",
  historyPolicy: "all_retained",
  members: ["deniz", "elif", "mert"],
  roles: [],
  bans: [],
  joinRequests: [],
  categories: [["genel", "Genel"]],
  channels: [
    {
      key: "genel",
      category: "genel",
      access: open,
      unread: 0,
      topic: "Istanbul chat: ferries, cay and weekend plans",
    },
    { key: "etkinlikler", category: "genel", access: open, unread: 0 },
    { key: "kahve", name: "Kahve", type: "voice", category: "genel", access: open },
  ],
  messages: ISTANBUL_MESSAGES,
  voice: {},
};

const HUB_DEV = {
  key: "hub-dev",
  name: "Yappers Dev",
  owner: "ada",
  admins: [],
  avatar: { from: "#4776e6", to: "#8e54e9", glyph: "&lt;/&gt;", available: true },
  joinPolicy: "open",
  historyPolicy: "from_grant",
  members: ["ada", "yusuf", "deniz", "sam"],
  roles: [
    {
      key: "maintainer",
      name: "Maintainer",
      permissions: [
        "delete_others_messages",
        "invite",
        "kick",
        "manage_channels",
        "send_message",
        "view_channel",
      ],
      members: ["yusuf"],
    },
    {
      key: "contributor",
      name: "Contributor",
      permissions: ["invite", "send_message", "view_channel"],
      members: ["deniz", "sam"],
    },
  ],
  bans: [],
  joinRequests: [],
  categories: [["project", "Project"]],
  channels: [
    {
      key: "dev",
      category: "project",
      access: open,
      unread: 5,
      // Two lines, on purpose: a channel topic's only line break is "\n".
      topic: "Rust, iroh and the desktop app.\nOpen an issue before a big PR.",
    },
    {
      key: "releases",
      category: "project",
      access: { kind: "announcement", writers: ["role:maintainer"] },
      unread: 1,
      topic: "Release notes and changelogs land here first",
    },
    { key: "bugs", category: "project", access: open, unread: 0 },
    {
      key: "maintainers",
      category: "project",
      access: { kind: "private", grantees: ["role:maintainer"] },
      unread: 0,
    },
    { key: "standup", name: "Standup", type: "voice", category: null, access: open },
  ],
  messages: HUB_DEV_MESSAGES,
  voice: {
    standup: [
      ["ada", 14, { via: "direct" }],
      ["yusuf", 9, { via: "relayed" }],
    ],
  },
};

const NIGHT_OWLS = {
  key: "night-owls",
  name: "Night Owls",
  relays: [
    "https://Night-Relay.Example.org",
    "https://Radio-Relay.Example.org",
    "https://Archive-Relay.Example.org",
  ],
  owner: "mert",
  admins: [],
  avatar: { from: "#141e30", to: "#4b6cb7", glyph: "NO", available: false },
  joinPolicy: "approval",
  historyPolicy: "all_retained",
  members: ["mert", "deniz", "sofia"],
  roles: [],
  bans: [],
  joinRequests: [],
  categories: [],
  channels: [
    { key: "late-night", category: null, access: open, unread: 0 },
    { key: "night-radio", name: "Night Radio", type: "voice", category: null, access: open },
  ],
  messages: NIGHT_OWLS_MESSAGES,
  voice: { "night-radio": [["mert", 95, { via: "direct" }]] },
};

const FILM_CLUB = {
  key: "film-club",
  name: "Film Club",
  relays: ["https://Film-Relay.Example.org"],
  owner: "lina",
  admins: [],
  avatar: null,
  joinPolicy: "approval",
  historyPolicy: "all_retained",
  // "lina-copy" is not Lina: a newer account that signed her exact name for this Space.
  members: ["lina", "deniz", "sofia", "mert", "lina-copy"],
  memberNames: { "lina-copy": "Lina Haddad" },
  roles: [],
  bans: [],
  joinRequests: [],
  categories: [],
  channels: [
    {
      key: "announcements",
      category: null,
      access: { kind: "announcement", writers: [] },
      unread: 1,
    },
    { key: "watchlist", category: null, access: open, unread: 1 },
    { key: "reviews", category: null, access: open, unread: 0 },
    { key: "screening-room", name: "Screening Room", type: "voice", category: null, access: open },
  ],
  messages: FILM_CLUB_MESSAGES,
  voice: {},
};

/** The one Space of the `new-space` scenario: freshly created, nothing said yet. */
export const SUNDAY_HIKES = {
  key: "sunday-hikes",
  name: "Sunday Hikes",
  owner: "deniz",
  admins: [],
  avatar: null,
  joinPolicy: "invite_only",
  historyPolicy: "all_retained",
  members: ["deniz"],
  roles: [],
  bans: [],
  joinRequests: [],
  categories: [],
  channels: [
    { key: "general", category: null, access: open, unread: 0 },
    { key: "trailhead", name: "Trailhead", type: "voice", category: null, access: open },
  ],
  messages: {},
  voice: {},
};

/** The Space a redeemed invite link joins. */
export const BOOK_CLUB = {
  key: "book-club",
  name: "Book Club",
  owner: "lina",
  admins: [],
  avatar: { from: "#11998e", to: "#38ef7d", glyph: "BC", available: true },
  joinPolicy: "invite_only",
  historyPolicy: "all_retained",
  members: ["lina", "deniz"],
  roles: [],
  bans: [],
  joinRequests: [],
  categories: [],
  channels: [
    { key: "this-month", category: null, access: open, unread: 1 },
  ],
  messages: {
    "this-month": [["lina", 20, "Welcome! This month we're reading Kitchen by Banana Yoshimoto"]],
  },
  voice: {},
};

export const DEFAULT_SPACES = [TOKYO_CREW, ISTANBUL, HUB_DEV, NIGHT_OWLS, FILM_CLUB];
