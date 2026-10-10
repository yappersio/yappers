// Fixture content mirroring the six concept mockups 1:1
// (docs/design/mockups/<exp>/index.html, owner decision of 2026-09-25), for
// the mockup-<exp>-chat and mockup-<exp>-voice scenarios (scenarios/mockups.mjs).
// Content is read from each mockup's own PEOPLE/SPACES/VOICE_PEOPLE script
// data, never invented, then passed through two filters:
//
// - the honesty rule (design-system Appendix B): nothing the app cannot
//   prove. A mockup's "seen by N" count, a named relay hop and a live
//   "speaking" glow are left out on this ground alone.
// - the scoped message/participant schema (scoped-state.mjs): it has no
//   field for a named relay or a "speaking" flag, so those stay out even
//   where the honesty rule would allow a provable version of them, because
//   there is nowhere to put one yet. Reactions and pins (S42/S41, wave 3) do
//   now have fields (`reactions`, `pinned`) and are transcribed from the
//   mockups' own `reacts`/`pins` data wherever it lands on a message this
//   fixture already models; a mockup that shows none for its active channel
//   (horizon) is mirrored as none, not invented.
//
// Every person key is namespaced <exp>-<key> so it can never collide with
// the default fixtures' own roster (sky's "sam" is a different person than
// the default scenarios' "sam") -- except the local account itself
// (`LOCAL_KEY`, "deniz"), reused as-is: it is the same viewer across every
// scenario, and `buildSpaceState`/`messageRecord` only recognise "my own
// message" and "my own space membership" by that exact key. Every mockup
// Space lists it as a member (`findMember` returning null would make
// `permissionsOf`/`listedChannels` treat the whole Space as unreadable).
//
// STATUS (P0, 2026-09-25): all six experiences are filled in from their own
// mockup at full fidelity for their active Space (its channels/categories,
// members with status text, its main text channel's messages, and its
// voice channel's participants), plus their other Spaces at switcher
// fidelity (name and place only, one empty channel each, so the switcher
// rail shows their real names). See the package report for the schema-gap
// and honesty-rule omissions each experience's own comments below name.

import { accountId } from "../ids.mjs";
import { LOCAL_KEY } from "./people.mjs";

const open = { kind: "open" };

// The two device-local artwork places (state/appearance/spaceArtStore.ts's
// `PlaceRef`, design-system 11.2): every mockup grades the same two owner
// photographs (tokyo-last-frame.png, istanbul-first-frame.png) per look, so a
// Space named for one of those two cities always points at the matching id,
// never a generated scene, in every experience below.
const ART_TOKYO = { kind: "artwork", id: "tokyo" };
const ART_ISTANBUL = { kind: "artwork", id: "istanbul" };

/** A `previewContacts()`-shaped contact record, built directly (bypassing `fixtures/people.mjs`'s own roster, which this module must not collide with or mutate). */
function contact(personKey, displayName, about, status) {
  return {
    accountId: accountId(personKey),
    state: "accepted",
    requestId: null,
    canAccept: false,
    canIgnore: false,
    canBlock: true,
    profile: { displayName, about: about ?? null, status: status ?? null, hasAvatar: false, revision: 1 },
  };
}

// ---------------------------------------------------------------------------
// sky (Open Sky): docs/design/mockups/sky/index.html, PEOPLE (line ~1313),
// SPACES.tokyo (active Space, line ~1342), VOICE_PEOPLE (line ~1656).

const SKY_TOKYO = {
  key: "sky-tokyo",
  name: "Tokyo Crew",
  owner: "sky-aiko",
  admins: [LOCAL_KEY],
  avatar: { from: "#ec9270", to: "#b5452a", glyph: "TC", available: true },
  joinPolicy: "approval",
  historyPolicy: "all_retained",
  members: [
    "sky-aiko",
    LOCAL_KEY,
    "sky-mert",
    "sky-lena",
    "sky-sam",
    "sky-yuki",
    "sky-ines",
    "sky-kenji",
    "sky-priya",
    "sky-tomas",
    "sky-hana",
  ],
  roles: [
    {
      key: "organizer",
      name: "Organizer",
      permissions: ["invite", "kick", "manage_channels", "send_message", "view_channel"],
      // The mockup's own "Organizers" member-list group (line 1365) lists
      // both Aiko and Deniz (the local viewer, every experience's own key).
      members: ["sky-aiko", LOCAL_KEY],
    },
  ],
  bans: [],
  joinRequests: [],
  categories: [
    ["lobby", "Lobby"],
    ["meetups", "Meetups"],
    ["voice", "Voice"],
  ],
  channels: [
    { key: "welcome", category: "lobby", access: open, unread: 0 },
    {
      key: "announcements",
      category: "lobby",
      access: { kind: "announcement", writers: ["role:organizer"] },
      unread: 1,
    },
    {
      key: "general",
      category: "lobby",
      access: open,
      unread: 0,
      topic: "Meetups, links and ramen reviews for the crew",
    },
    { key: "saturday-rooftop", category: "meetups", access: open, unread: 2 },
    { key: "photos", category: "meetups", access: open, unread: 12 },
    { key: "food-spots", category: "meetups", access: open, unread: 0 },
    {
      key: "organizers",
      category: "meetups",
      access: { kind: "private", grantees: ["role:organizer"] },
      unread: 0,
    },
    { key: "rooftop", name: "Rooftop", type: "voice", category: "voice", access: open },
    { key: "lofi", name: "Late-night lofi", type: "voice", category: "voice", access: open },
    { key: "study", name: "Study room", type: "voice", category: "voice", access: open },
  ],
  messages: {
    // SPACES.tokyo.msgs, "Today", flattened from grouped lines; <e>/<c>/<m>
    // markup rendered to plain text (an emoji inline, a channel name as
    // plain text, an @mention as plain text). "seen: N" (a specific reader
    // count) is dropped: the schema's own `delivery` is only "sent" or
    // "delivered" (design-system Appendix B; deliveryTickModel.ts).
    general: [
      [
        "sky-aiko",
        130,
        "Rooftop meetup is confirmed for Saturday! Shibuya, 7 pm. Bring a jacket, it gets windy up there.",
      ],
      ["sky-aiko", 129, "I'll pin the exact spot in #saturday-rooftop tomorrow morning."],
      ["sky-mert", 127, "I'm in! Landing at Haneda on Friday night"],
      ["sky-mert", 126, "Bu arada, the new onboarding video is so good. Who made the Istanbul frames?"],
      [
        "sky-lena",
        124,
        "That was me, plus a lot of pixel pushing. Here's a still from the rooftop test:",
        {
          attachments: [
            { file: "rooftop-test-04.png", type: "image/png", bytes: 2_460_000, state: "available" },
          ],
          // sky mockup line ~1381: reacts: [["🔥", 5, true], ["😍", 3, false]].
          reactions: [["🔥", 5, true], ["😍", 3]],
        },
      ],
      ["sky-sam", 122, "Wait, is that dome real? I need to see it in person."],
      ["sky-sam", 121, "@Deniz you know the area, can we get up there?"],
      [
        LOCAL_KEY,
        119,
        "It's the old weather station next to the tower. The rooftop bar has the best view of it.",
        { edited: true },
      ],
      [
        LOCAL_KEY,
        117,
        "I'll bring the spare mic too, so we can keep the voice room open for whoever can't make it.",
        { delivery: "sent" },
      ],
    ],
  },
  voice: {
    // VOICE_PEOPLE, minus the local device (that scenario's own connection
    // is set below) and minus each person's `speaking` flag (no field in
    // `participantRecord`). VOICE_PEOPLE's own "ms" is each person's round
    // trip (`rttMs`, `scoped_space_presence`'s own reading), not a join
    // time: `sinceMs` here is a plain, arbitrary-but-ordered join time
    // instead, decreasing so the join order matches the mockup's own plain
    // list (Aiko, Deniz [you], Lena, Mert -- P5's visual review P5-V-4;
    // Deniz's own since is `localSinceMinutes` below).
    rooftop: [
      ["sky-aiko", 40, { via: "direct", rttMs: 24 }],
      ["sky-lena", 20, { deafened: true, via: "direct", rttMs: 61 }],
      ["sky-mert", 10, { via: "relayed", rttMs: 148 }],
    ],
  },
};

const SKY_ISTANBUL = {
  key: "sky-istanbul",
  name: "Istanbul",
  owner: LOCAL_KEY,
  admins: ["sky-elif"],
  avatar: null,
  joinPolicy: "invite_only",
  historyPolicy: "all_retained",
  members: [LOCAL_KEY, "sky-elif", "sky-can", "sky-zeynep", "sky-aiko"],
  roles: [],
  bans: [],
  joinRequests: [],
  categories: [],
  channels: [{ key: "genel", category: null, access: open, unread: 0 }],
  messages: {},
  voice: {},
};

/** A switcher-only Space: real name and place, one empty channel, nobody's history. */
function skyMinimalSpace(key, name, owner) {
  return {
    key,
    name,
    owner,
    admins: [],
    avatar: null,
    joinPolicy: "approval",
    historyPolicy: "all_retained",
    members: [owner, LOCAL_KEY],
    roles: [],
    bans: [],
    joinRequests: [],
    categories: [],
    channels: [{ key: "general", category: null, access: open, unread: 0 }],
    messages: {},
    voice: {},
  };
}

const SKY_SPACES = [
  SKY_TOKYO,
  SKY_ISTANBUL,
  skyMinimalSpace("sky-owls", "Night Owls", "sky-noor"),
  skyMinimalSpace("sky-aurora", "Aurora Lab", "sky-yuki"),
  skyMinimalSpace("sky-harbor", "Harbor Makers", "sky-ines"),
];

const SKY_CONTACTS = [
  contact("sky-aiko", "Aiko Tanaka", null, "Online"),
  contact("sky-mert", "Mert Kaya", null, "Online"),
  contact("sky-lena", "Lena Vogel", null, "Online"),
  contact("sky-sam", "Sam Okafor", null, "Online"),
  contact("sky-yuki", "Yuki Mori", null, "Editing photos"),
  contact("sky-ines", "In\u00eas Duarte", null, "Online"),
  contact("sky-kenji", "Kenji Sato", null, "Away for 20 min"),
  contact("sky-priya", "Priya Nair", null, "Last synced 2 h ago"),
  contact("sky-tomas", "Tom\u00e1s Ruiz", null, "Last synced yesterday"),
  contact("sky-hana", "Hana Kim", null, "Last synced Monday"),
  contact("sky-elif", "Elif Demir", null, "Reading #genel"),
  contact("sky-can", "Can \u00d6zt\u00fcrk", null, "Online"),
  contact("sky-zeynep", "Zeynep Arslan", null, "Online"),
  contact("sky-noor", "Noor Haddad", null, "Online"),
];

// ---------------------------------------------------------------------------
// night (Night Transit): docs/design/mockups/night/index.html, PEOPLE (line
// ~910), SPACES (line ~931), ORDER (line ~1105). "tokyo" (Tokyo Crew) is the
// mockup's own active Space (`state.space`, line ~1386).
//
// The mockup's own local/viewer person is "arda", not "deniz": only arda's
// messages ever carry a delivery tick, the composer footer avatar is
// literally av('arda', ...) (line ~1261), the edit button only shows for
// m.who === 'arda' (line ~1303), and both the voice rider list and the big
// voice-tile view tag id === 'arda' with a "you" label (lines ~1234,
// ~1321). PEOPLE also happens to contain an unrelated "deniz" key (Deniz
// Aksoy, a regular other member, never tagged "you") -- a coincidence with
// this fixture set's own LOCAL_KEY string, not a signal; arda maps to
// LOCAL_KEY below and "deniz" stays a namespaced regular member
// ("night-deniz-8"). No separate VOICE_PEOPLE block exists in this mockup:
// SPACES.tokyo.voice.riders already lists the lounge's participants inline.

const NIGHT_TOKYO = {
  key: "night-tokyo",
  name: "Tokyo Crew",
  owner: "night-kenji-8",
  admins: [LOCAL_KEY],
  // SPACES.tokyo.line ('#45E3FF') as one stop, kenji's own dark gradient
  // stop ('#0b4660', PEOPLE.kenji.g[0]) as the other -- kenji is the
  // Tokyo-side anchor of this space's chat.
  avatar: { from: "#45E3FF", to: "#0b4660", glyph: "TK", available: true },
  joinPolicy: "approval",
  historyPolicy: "all_retained",
  members: [
    "night-kenji-8",
    "night-mira-27",
    "night-deniz-8",
    "night-selin-10",
    "night-lucas-2",
    LOCAL_KEY,
    "night-yuki-15",
    "night-tomas-5",
    "night-ayse-2",
  ],
  // night mockup draws no role pill anywhere (grepped for "organizer" and
  // "admin", neither appears): unlike sky/lens/horizon/pixel/relay, this
  // experience names no custom role at all (P3 visual review).
  roles: [],
  bans: [],
  joinRequests: [],
  // SPACES.tokyo.cats: 'General', 'Projects', 'Voice'.
  categories: [
    ["general", "General"],
    ["projects", "Projects"],
    ["voice", "Voice"],
  ],
  channels: [
    { key: "welcome", category: "general", access: open, unread: 0 },
    { key: "announcements", category: "general", access: open, unread: 0 },
    {
      key: "general",
      category: "general",
      access: open,
      unread: 0,
      topic: "Everyday chatter for the crew — Tokyo nights, Istanbul mornings",
    },
    { key: "photo-walks", category: "general", access: open, unread: 3 },
    { key: "ramen-radar", category: "general", access: open, unread: 0 },
    // mockup marks this one `mention: 2`; the fixture schema only has a
    // single `unread` number, so the mention count is folded into it.
    { key: "trip-planning", category: "general", access: open, unread: 2 },
    { key: "meetup-poster", category: "projects", access: open, unread: 1 },
    { key: "zine-issue-3", category: "projects", access: open, unread: 0 },
    {
      key: "design-crit",
      category: "projects",
      access: { kind: "private", grantees: ["role:organizer"] },
      unread: 0,
    },
    // mockup marks this one `muted: true` (a per-viewer notification
    // preference); there is no such field on this schema's channel shape,
    // so it is dropped and just rendered as a normal open channel.
    { key: "hub-feedback", category: "projects", access: open, unread: 0 },
    { key: "lounge", name: "Lounge", type: "voice", category: "voice", access: open },
    { key: "rooftop", name: "Rooftop Radio", type: "voice", category: "voice", access: open },
    {
      key: "quiet-car",
      name: "Quiet Car",
      type: "voice",
      category: "voice",
      access: { kind: "private", grantees: ["role:organizer"] },
    },
  ],
  messages: {
    // SPACES.tokyo.messages, "Today", flattened from grouped lines the
    // same way sky's were (one array entry per line, decrementing
    // minutesAgo). Reactions, the reply-to quote on lucas's line, the
    // "Delivered to N devices" / "Sent, waiting for a peer" tooltips and
    // the attachment's pixel dimensions / "from 2 peers" sourcing note
    // are all dropped: no field for any of them on this schema, and the
    // honesty rule (design-system Appendix B) would drop the specific
    // counts anyway even if there were.
    general: [
      [
        "night-kenji-8",
        132,
        "Tower just switched to the winter lights \ud83d\uddfc The rooftop at Hamamatsuch\u014d is open till midnight if anyone wants to shoot it.",
      ],
      ["night-kenji-8", 131, "Bringing the tripod. Not the good one."],
      [
        "night-mira-27",
        129,
        "omw \ud83d\ude83 last Yamanote is 00:30 so I'm not staying forever",
        // night mockup line ~961: reacts: [['\ud83d\ude83', 2]].
        { reactions: [["\ud83d\ude83", 2]] },
      ],
      [
        "night-deniz-8",
        126,
        "Selin finished the poster background for the meetup \u2014 Galata and Ayasofya, pixel by pixel.",
      ],
      [
        "night-deniz-8",
        125,
        null,
        {
          attachments: [
            { file: "poster-bg-galata.png", type: "image/png", bytes: 9_000_000, state: "available" },
          ],
        },
      ],
      ["night-deniz-8", 124, "\u00c7ok g\u00fczel oldu, de\u011fil mi? \ud83e\udd29"],
      [
        LOCAL_KEY,
        121,
        "That view never gets old. Put Tokyo Tower on the left and the poster is done.",
        // night mockup line ~963: reacts: [['🗼', 3, true], ['❤️', 2]].
        { edited: true, reactions: [["🗼", 3, true], ["❤️", 2]] },
      ],
      [
        "night-lucas-2",
        118,
        "One metro line connecting both towers, a station for everyone's city. I'll mock it up tomorrow morning \u2615",
      ],
      [
        LOCAL_KEY,
        115,
        "Love it. The relay fallback shipped too \u2014 @Lucas you can join voice from the hotel Wi-Fi tonight.",
        { delivery: "sent" },
      ],
      // night mockup's own `incoming` field (line ~967), not its `messages`
      // array: "Harika \ud83c\udf89 Lounge in 5? I'll bring the \u00e7ay." plays in
      // as a live event during the mockup's own scripted demo, arriving
      // after deniz's typing indicator (line ~1281) -- at the capture
      // moment it has not arrived yet, so it does not belong in history
      // (P3 visual review).
    ],
  },
  voice: {
    // SPACES.tokyo.voice.riders, minus arda (that's LOCAL_KEY, wired
    // separately) and minus mira's `speaking` tag and lucas's relay region
    // label ('euc1') -- neither a live speaking flag nor a named relay hop
    // has a field in `participantRecord`. `sinceMs` is a plain,
    // arbitrary-but-ordered join time (see VSTATE.rooftop's own comment
    // above the same rework in sky): the mockup's own riders order is Arda
    // (you, wired below with the highest `localSinceMinutes`), Mira, Deniz,
    // Lucas. Each one's own `rttMs` is its own voice-tile "path" reading
    // (line ~1313: mira 9 ms, deniz 212 ms direct; line ~1250/1315: lucas
    // 118 ms via relay euc1) -- not the Space-wide peers netmap's own
    // different numbers for the same people, a separate reading.
    lounge: [
      ["night-mira-27", 30, { rttMs: 9 }],
      ["night-deniz-8", 20, { deafened: true, rttMs: 212 }],
      ["night-lucas-2", 10, { via: "relayed", rttMs: 118 }],
    ],
  },
};

/** A switcher-only Space: real name and place, one empty channel, nobody's history. `unread` seeds that one channel's `unreadCount` (0 for no switcher dot). */
function nightMinimalSpace(key, name, owner, unread = 0) {
  return {
    key,
    name,
    owner,
    admins: [],
    avatar: null,
    joinPolicy: "approval",
    historyPolicy: "all_retained",
    members: [owner, LOCAL_KEY],
    roles: [],
    bans: [],
    joinRequests: [],
    categories: [],
    channels: [{ key: "general", category: null, access: open, unread }],
    messages: {},
    voice: {},
  };
}

// Every key below is `night-<space>`, except the three renamed for their own
// line colour (the comment on each says why): `switcherModel.ts`'s Space
// item carries no colour field of its own -- `palettes.ts`'s `lineColor`
// hashes the *derived* spaceId (`ids.mjs`'s `spaceId(key)`, not `key`
// itself) into one of `NIGHT_LINES`' six non-artwork slots, so landing a
// specific Space on a specific line (design-system 4.2's own "Hub Dev
// violet, Night Owls pink, Film Club lime") means search-picking a key
// whose hash lands there, not choosing a colour directly. The mockup's own
// display name (its own second argument here) is unaffected either way.
const NIGHT_SPACES = [
  NIGHT_TOKYO,
  // SPACES.istanbul: selin anchors most of its messages in the mockup.
  nightMinimalSpace("night-istanbul", "Istanbul", "night-selin-10"),
  // SPACES.hubdev: lucas anchors its messages ("Relay fallback... merged").
  // night mockup line ~1031: `unread: true` -- this Space's own switcher dot
  // (P5/Night visual review); "-14" lands spaceId("night-hubdev-14") on
  // NIGHT_LINES[2] (violet, SPACES.hubdev's own line colour).
  nightMinimalSpace("night-hubdev-14", "Yappers Dev", "night-lucas-2", 2),
  // SPACES.owls: mira opens its chat ("The last train is always..."). "-3"
  // lands spaceId("night-owls-3") on NIGHT_LINES[3] (pink, SPACES.owls's own
  // line colour) -- no unread dot: the mockup does not mark `owls.unread`.
  nightMinimalSpace("night-owls-3", "Night Owls", "night-mira-27"),
  // SPACES.film: tomas opens its chat ("Friday: Perfect Days."). night
  // mockup line ~1083: `unread: true`, same as hubdev above; "-2" lands
  // spaceId("night-film-2") on NIGHT_LINES[4] (lime, SPACES.film's own line
  // colour).
  nightMinimalSpace("night-film-2", "Film Club", "night-tomas-5", 1),
];

const NIGHT_CONTACTS = [
  contact("night-kenji-8", "Kenji Mori", null, "Online"),
  contact("night-mira-27", "Mira Lindqvist", null, "Online"),
  contact("night-deniz-8", "Deniz Aksoy", null, "Online"),
  // SPACES.tokyo.peers.direct tags selin's row with the extra 'idle' flag.
  contact("night-selin-10", "Selin Arslan", null, "Idle"),
  // SPACES.tokyo.peers.relay: lucas is still connected, just over relay;
  // the status string names no relay hop, same reasoning as the voice
  // participant flags above.
  contact("night-lucas-2", "Lucas Ferreira", null, "Online"),
  // SPACES.tokyo.peers.offline: ['yuki','2 h ago'], ['tomas','yesterday'],
  // ['ayse','3 days ago'] -- phrased the same way sky's own offline
  // contacts were ("Last synced ... ago").
  contact("night-yuki-15", "Yuki Tanaka", null, "Last synced 2 h ago"),
  contact("night-tomas-5", "Tom\u00e1s Rivera", null, "Last synced yesterday"),
  contact("night-ayse-2", "Ay\u015fe Y\u0131ld\u0131z", null, "Last synced 3 days ago"),
];

// ---------------------------------------------------------------------------
// lens (Aperture): docs/design/mockups/lens/index.html -- PEOPLE (line 825),
// SPACE_DATA (line 832, the real content the runtime SPACES clones from),
// ORDER (line 973), state.space === 'tokyo' (line 980, the active Space).
// No separate VOICE_PEOPLE constant exists; tokyo's voice roster is the
// inline SPACE_DATA.tokyo.voice.people / hereList.
//
// Owner: mei carries the "Organizer" role badge on her incoming message
// (line 862, role: 'Organizer') -- the only explicit role signal in this
// Space's data -- so she is modelled as the owner/organizer.

const LENS_TOKYO = {
  key: "lens-tokyo",
  name: "Tokyo Crew",
  owner: "lens-mei",
  admins: [LOCAL_KEY],
  avatar: { from: "#ff8a65", to: "#5c4fae", glyph: "TC", available: true },
  joinPolicy: "approval",
  historyPolicy: "all_retained",
  members: [
    "lens-mei",
    LOCAL_KEY,
    "lens-aiko",
    "lens-emre",
    "lens-jonas",
    "lens-kenji",
    "lens-sofia",
    "lens-lucas",
    "lens-ana",
    "lens-ingrid",
  ],
  roles: [
    {
      key: "organizer",
      name: "Organizer",
      permissions: ["invite", "kick", "manage_channels", "send_message", "view_channel"],
      members: ["lens-mei"],
    },
  ],
  bans: [],
  joinRequests: [],
  categories: [
    ["planning", "Planning"],
    ["city-notes", "City notes"],
    ["voice", "Voice"],
  ],
  channels: [
    {
      key: "announcements",
      category: "planning",
      access: { kind: "announcement", writers: ["role:organizer"] },
      unread: 0,
    },
    {
      key: "trip-planning",
      category: "planning",
      access: open,
      unread: 0,
      topic: "Istanbul, 12–19 October · flights, ferries and where we eat",
    },
    { key: "photo-walks", category: "planning", access: open, unread: 3 },
    {
      key: "lodging",
      category: "planning",
      access: { kind: "private", grantees: ["role:organizer"] },
      unread: 0,
    },
    { key: "food-map", category: "city-notes", access: open, unread: 1 },
    { key: "nihongo-corner", category: "city-notes", access: open, unread: 0 },
    { key: "turkce-101", name: "t\u00fcrk\u00e7e-101", category: "city-notes", access: open, unread: 0 },
    { key: "lounge", name: "Lounge", type: "voice", category: "voice", access: open },
    { key: "rooftop", name: "Rooftop", type: "voice", category: "voice", access: open },
  ],
  messages: {
    // trip-planning, "Today" log, oldest first -- mei's own "incoming"
    // bubble (not part of the log) stays out, below. Dropped per message:
    // reacts (no reactions field), the id: 'm-itin' DOM anchor (not
    // content), and tick/edited timestamps collapse to the schema's boolean
    // edited / two-state delivery.
    "trip-planning": [
      [
        "lens-jonas",
        145,
        "Same flight as Mei from Frankfurt, LH 1300. I'll wait at arrivals so we can all take the metro in together",
        // lens mockup's own channel.pins: 4 (line ~849); the mockup names no
        // specific pinned messages, so these four logistics messages stand
        // in for them, keeping pinnedCount honestly derived from real data.
        { pinned: true },
      ],
      ["lens-emre", 124, "Ho\u015f geldiniz in advance \ud83d\ude04"],
      [
        "lens-emre",
        123,
        "View from my balcony this morning: Galata on the left, the Golden Horn ferries on the right",
        {
          attachments: [
            { file: "IMG_4127.jpg", type: "image/jpeg", bytes: 2_400_000, state: "available" },
          ],
          // lens mockup line ~856: reacts: [['😍', 4, true], ['🔥', 2]].
          reactions: [["😍", 4, true], ["🔥", 2]],
        },
      ],
      [
        LOCAL_KEY,
        107,
        "Emre, harika! On day one we're taking the Karak\u00f6y \u2192 Kad\u0131k\u00f6y ferry. Best first view of the city, trust me",
        { edited: true, pinned: true },
      ],
      [
        "lens-aiko",
        98,
        "Can we keep one evening free for a proper meyhane? Emre promised rak\u0131 lessons \ud83d\ude02",
      ],
      [
        "lens-emre",
        96,
        "S\u00f6z verdim. Friday, Asmal\u0131mescit. I'll book a table for six",
        { pinned: true },
      ],
      [
        LOCAL_KEY,
        91,
        "Itinerary v3: added the Princes' Islands day and the ferry times",
        {
          delivery: "sent",
          pinned: true,
          attachments: [
            { file: "Istanbul itinerary v3.pdf", type: "application/pdf", bytes: 1_240_000, state: "available" },
          ],
        },
      ],
      // lens mockup's own `incoming` field (line ~862), not its log: Mei's
      // "Perfect \ud83d\ude4c Saving it for the plane" / "I'll be offline for 12
      // hours..." pair plays in as a live event during the mockup's own
      // scripted demo (its own Organizer-pilled typing indicator, line
      // ~1131: "Mei is typing..."); at the capture moment it has not
      // arrived yet, so it does not belong in history (P3 visual review).
    ],
  },
  voice: {
    // voice.lounge says mei/aiko/emre are in Lounge; hereList adds mei
    // speaking (no speaking field -- dropped), aiko deafened, emre reached
    // "via relay" (no named relay hop either -- just via: "relayed"). Only
    // one call-wide duration is given (since: 1:12:04), and no per-person
    // round trip either, so `sinceMs` here is only a plain, arbitrary but
    // ordered join time, decreasing so the join order matches the mockup's
    // own plain list: Mei, Aiko, Emre, Deniz (you, wired below with the
    // lowest `localSinceMinutes` -- the mockup's own list puts the viewer
    // last).
    lounge: [
      ["lens-mei", 40, {}],
      ["lens-aiko", 30, { deafened: true }],
      ["lens-emre", 20, { via: "relayed" }],
    ],
  },
};

/** A switcher-only Space: real name and place, one empty channel, nobody's history. */
function lensMinimalSpace(key, name, owner) {
  return {
    key,
    name,
    owner,
    admins: [],
    avatar: null,
    joinPolicy: "approval",
    historyPolicy: "all_retained",
    members: [owner, LOCAL_KEY],
    roles: [],
    bans: [],
    joinRequests: [],
    categories: [],
    channels: [{ key: "general", category: null, access: open, unread: 0 }],
    messages: {},
    voice: {},
  };
}

const LENS_SPACES = [
  LENS_TOKYO,
  // istanbul: "can" posts the Space's first message (the Saturday
  // photo-walk announcement), so he is the owner stand-in.
  lensMinimalSpace("lens-istanbul", "Istanbul", "lens-can"),
  // fjord ("Fjord Walkers"): "ingrid" posts the trail report and organises
  // Saturday's lift.
  lensMinimalSpace("lens-fjord", "Fjord Walkers", "lens-ingrid"),
  // night ("Night Shift"): "lucas" opens the discussion.
  lensMinimalSpace("lens-night", "Night Shift", "lens-lucas"),
  // kiln ("Kiln & Co"): "sofia" opens the discussion.
  lensMinimalSpace("lens-kiln", "Kiln & Co", "lens-sofia"),
];

const LENS_CONTACTS = [
  contact("lens-mei", "Mei Tanaka", null, "Online"),
  contact("lens-jonas", "Jonas Weber", null, "Online"),
  contact("lens-emre", "Emre Kaya", null, "Online"),
  contact("lens-aiko", "Aiko Mori", null, "Online"),
  contact("lens-kenji", "Kenji Watanabe", null, "Last seen 2 h ago"),
  contact("lens-sofia", "Sofia Reyes", null, "Online"),
  contact("lens-lucas", "Lucas Moreau", null, "Online"),
  contact("lens-ana", "Ana Costa", null, "Last seen 3 days ago"),
  contact("lens-ingrid", "Ingrid Solberg", null, "Online"),
  contact("lens-can", "Can \u00d6zt\u00fcrk", null, "Online"),
];

// ---------------------------------------------------------------------------
// horizon (Horizon): docs/design/mockups/horizon/index.html -- person
// registry `P` (line ~892), the Space list `SPACES` (line ~922, an array),
// per-space content `DATA` (line ~935). `state = { space: "tokyo", channel:
// "general", ... }` (line ~1043) and boot() (line ~1710) confirm "tokyo" is
// the active Space; the voice frame's boot path hardcodes `state.voice = {
// space: "tokyo", channel: "lounge", ... }` (line 1717), confirming
// "lounge" as the connected voice channel.
//
// The mockup's own member-list marks "emre" as "You" (DATA.tokyo.members.
// online), so `emre` maps to the bare LOCAL_KEY import, never namespaced.

const HORIZON_TOKYO = {
  key: "horizon-tokyo",
  name: "Tokyo Crew",
  // Owner/admin from DATA.tokyo.members.online's role field: aiko ->
  // "Owner", deniz -> "Admin"; emre (the local viewer, "You") holds no role
  // here, unlike the other mockups -- kept faithful rather than granting
  // LOCAL_KEY an admin badge it was not given.
  owner: "horizon-aiko",
  admins: ["horizon-deniz"],
  // No explicit space-color swatch exists in SPACES/DATA (unlike each
  // person's own P[key].g gradient); picked from the mockup's own Tokyo
  // scene hues (--env-terracotta / --env-tower CSS vars, line ~89-90).
  avatar: { from: "#d2653f", to: "#c9442c", glyph: "TC", available: true },
  joinPolicy: "approval",
  historyPolicy: "all_retained",
  members: [
    "horizon-aiko",
    "horizon-deniz",
    LOCAL_KEY,
    "horizon-kenji",
    "horizon-lena",
    "horizon-mateo",
    "horizon-yuki",
    "horizon-burak",
    "horizon-hana",
    "horizon-jonas",
    "horizon-omar",
    "horizon-sofia",
  ],
  roles: [],
  bans: [],
  joinRequests: [],
  categories: [
    ["channels", "Channels"],
    ["voice", "Voice"],
  ],
  channels: [
    {
      key: "announcements",
      category: "channels",
      access: { kind: "announcement", writers: ["member:horizon-aiko"] },
      unread: 0,
    },
    {
      key: "general",
      category: "channels",
      access: open,
      unread: 0,
      topic: "Trip talk, photos and everything in between",
    },
    { key: "photos", category: "channels", access: open, unread: 4 },
    {
      // DATA.tokyo marks this `private: true` with no grantee list of its
      // own. The mockup shows it (lock and badge) in the viewer's channel
      // list, so the viewer is granted along with the owner and the admin.
      key: "trip-planning",
      category: "channels",
      access: { kind: "private", grantees: ["member:horizon-aiko", "member:horizon-deniz", `member:${LOCAL_KEY}`] },
      // The mockup's own badge is `mention: 2`, a distinct highlighted-badge
      // kind from a plain `unread` count; folded into `unread`.
      unread: 2,
    },
    { key: "nihongo", name: "nihongo-practice", category: "channels", access: open, unread: 0 },
    { key: "lounge", name: "Lounge", type: "voice", category: "voice", access: open },
    { key: "late", name: "Late Night", type: "voice", category: "voice", access: open },
    { key: "study", name: "Study Room", type: "voice", category: "voice", access: open },
  ],
  messages: {
    // DATA.tokyo.msgs.general, oldest first. The mockup's own scripted
    // "arrive" message (deniz, 09:32, line ~966) is a live event the demo
    // plays in after the static history, alongside its own "Deniz is
    // typing..." indicator (line ~1273) -- at the capture moment it has not
    // arrived yet, so it does not belong here (P3 visual review corrects an
    // earlier "genuine content, keep it" call).
    general: [
      [
        "horizon-deniz",
        150,
        "G\u00fcnayd\u0131n from Istanbul \u2600\ufe0f Who's still in for the October trip?",
      ],
      [
        "horizon-aiko",
        136,
        "Me! And look at the sky over Minato this morning. Shot it from the Tower deck \ud83d\uddfc",
        { attachments: [{ file: "tower-deck.png", type: "image/png", bytes: 2_400_000, state: "available" }] },
      ],
      ["horizon-lena", 127, "Count me in. Bringing the good camera this time, promise", { edited: true }],
      [
        "horizon-mateo",
        124,
        "Itinerary draft is up, edit away \ud83d\udc47",
        {
          attachments: [
            { file: "istanbul-itinerary-v3.pdf", type: "application/pdf", bytes: 1_200_000, state: "available" },
          ],
        },
      ],
      [LOCAL_KEY, 118, "Harika! I'll open the Lounge tonight so we can plan the Istanbul days"],
      [LOCAL_KEY, 117, "Uploading my notes from the last trip too", { delivery: "sent" }],
    ],
  },
  voice: {
    // DATA.tokyo's lounge channel's `joined` array (the authoritative
    // connected roster once `state.voice` points at it -- the render code
    // prefers `c.joined` over `c.people` for a connected channel) minus the
    // local device ("emre"). Flag legend: s = speaking (dropped, no schema
    // field), m = muted, d = deafened, r = relayed. Note: the member panel
    // also marks "kenji" as "In Lounge", but he is absent from `joined`
    // (only present in the channel's separate, smaller `people` preview
    // list) -- treated as a mockup authoring inconsistency and left out,
    // following `joined` as ground truth, per the coordinator's own guidance.
    // `sinceMs` is a plain, arbitrary but ordered join time (no per-person
    // round trip in this mockup either): decreasing so the join order
    // matches `joined`'s own array order, Lena, Aiko, Emre (you, wired below
    // with a since between Aiko's and Mateo's), Mateo.
    lounge: [
      ["horizon-lena", 40, { deafened: true, via: "direct" }],
      ["horizon-aiko", 30, { via: "direct" }],
      ["horizon-mateo", 10, { via: "relayed" }],
    ],
  },
};

/** A switcher-only Space: real name and place, one empty channel, nobody's history. */
function horizonMinimalSpace(key, name, owner) {
  return {
    key,
    name,
    owner,
    admins: [],
    avatar: null,
    joinPolicy: "approval",
    historyPolicy: "all_retained",
    members: [owner, LOCAL_KEY],
    roles: [],
    bans: [],
    joinRequests: [],
    categories: [],
    channels: [{ key: "general", category: null, access: open, unread: 0 }],
    messages: {},
    voice: {},
  };
}

// SPACES order minus "tokyo" (moved to active/first): kernel, owls,
// istanbul, synth, trail, family.
const HORIZON_SPACES = [
  HORIZON_TOKYO,
  horizonMinimalSpace("horizon-kernel", "Kernel Club", "horizon-can"),
  horizonMinimalSpace("horizon-owls", "Night Owls", "horizon-hana"),
  horizonMinimalSpace("horizon-istanbul", "Istanbul", "horizon-selin"),
  horizonMinimalSpace("horizon-synth", "Synth Club", "horizon-ines"),
  horizonMinimalSpace("horizon-trail", "North Trail", "horizon-jonas"),
  horizonMinimalSpace("horizon-family", "Kaya Family", "horizon-anne"),
];

const HORIZON_CONTACTS = [
  contact("horizon-aiko", "Aiko Tanaka", null, "In Lounge"),
  contact("horizon-deniz", "Deniz Ayd\u0131n", null, "Online"),
  contact("horizon-kenji", "Kenji Mori", null, "In Lounge"),
  contact("horizon-lena", "Lena Vogel", null, "In Lounge"),
  contact("horizon-mateo", "Mateo Ruiz", null, "Online"),
  contact("horizon-yuki", "Yuki Sato", null, "In Study Room"),
  contact("horizon-burak", "Burak Demir", null, "Last seen 2 h ago"),
  contact("horizon-hana", "Hana Kim", null, "Last seen yesterday"),
  contact("horizon-jonas", "Jonas Weber", null, "Last seen 3 days ago"),
  contact("horizon-omar", "Omar Haddad", null, "Last seen last week"),
  contact("horizon-sofia", "Sofia Mar\u00edn", null, "Last seen last week"),
  contact("horizon-can", "Can \u00d6zt\u00fcrk", null, "Last seen 1 h ago"),
  contact("horizon-selin", "Selin Y\u0131ld\u0131z", null, "In \u00c7ay Bah\u00e7esi"),
  contact("horizon-ines", "In\u00eas Costa", null, "Last seen 2 days ago"),
  contact("horizon-anne", "Annem", null, "Online"),
];

// ---------------------------------------------------------------------------
// pixel (Pixel City): docs/design/mockups/pixel/index.html -- PEOPLE (line
// 846), YOU (line 860, "deniz" -- the same local viewer key as every other
// experience, mapped to LOCAL_KEY rather than namespaced), SPACES (line
// 1019, an array of six space objects), S = { space: 'tokyo', ... } (line
// 1149, the active Space), VSTATE + VOICE (lines 1481-1487, Rooftop's
// connected participants and their mute/deafen/relay flags).

const PIXEL_TOKYO = {
  key: "pixel-tokyo",
  name: "Tokyo Crew",
  owner: "pixel-kenji",
  admins: ["pixel-elif"],
  // Landmark hues from LM.tokyo's palette (line 873): a red-orange pair.
  avatar: { from: "#d9482b", to: "#9b2d1a", glyph: "TC", available: true },
  joinPolicy: "approval",
  historyPolicy: "all_retained",
  members: [
    "pixel-kenji",
    LOCAL_KEY,
    "pixel-elif",
    "pixel-mert",
    "pixel-sofia",
    "pixel-aiko",
    "pixel-can",
    "pixel-lucas",
    "pixel-yuki",
  ],
  roles: [
    {
      key: "staff",
      name: "Staff",
      permissions: ["invite", "kick", "manage_channels", "send_message", "view_channel"],
      members: ["pixel-kenji", "pixel-elif"],
    },
  ],
  bans: [],
  joinRequests: [],
  categories: [
    ["info", "Info"],
    ["chat", "Chat"],
    ["voice", "Voice"],
  ],
  channels: [
    { key: "announcements", category: "info", access: { kind: "announcement", writers: ["role:staff"] }, unread: 0 },
    { key: "welcome", category: "info", access: open, unread: 0 },
    {
      key: "general",
      category: "chat",
      access: open,
      unread: 0,
      topic: "Plans, photos and everything in between",
    },
    { key: "photos", category: "chat", access: open, unread: 3 },
    // Mockup gives "mention: 2" for this channel, not a total unread count;
    // the schema has only a plain unread count, so the mention count is
    // reused as the closest available number.
    { key: "trip-istanbul", category: "chat", access: open, unread: 2 },
    { key: "food-spots", category: "chat", access: open, unread: 0 },
    { key: "organizers", category: "chat", access: { kind: "private", grantees: ["role:staff"] }, unread: 0 },
    { key: "rooftop", name: "Rooftop", type: "voice", category: "voice", access: open },
    { key: "study", name: "Study room", type: "voice", category: "voice", access: open },
  ],
  messages: {
    // SPACES[0].msgs, flattened from grouped `lines[]` entries; @mention
    // markup rendered to plain text. minutesAgo derived from the real
    // 13:52-14:11 clock span, anchored so the last ("sent") message reads
    // as 1 minute ago.
    general: [
      ["pixel-kenji", 20, "Flights booked! HND \u2192 IST on Oct 14, landing 06:10 \ud83d\udeec"],
      ["pixel-aiko", 18, "06:10 is brutal. Is anyone in Istanbul even awake at that hour?"],
      ["pixel-elif", 17, "Me, with simit and \u00e7ay. I\u2019ll be at arrivals \ud83d\ude4b\u200d\u2640\ufe0f"],
      ["pixel-elif", 16, "Kahvalt\u0131 first, sleep later. Non-negotiable."],
      ["pixel-mert", 14, "Galata\u2019da bulu\u015fal\u0131m, sonra vapurla Kad\u0131k\u00f6y\u2019e ge\u00e7eriz."],
      ["pixel-sofia", 13, "Translation for the rest of us? \ud83d\ude05"],
      [
        "pixel-elif",
        9,
        "Karak\u00f6y\u2019den 18:30 vapuru \ud83c\udf05 this is the view, I promise",
        {
          attachments: [{ file: "vapur-1830.png", type: "image/png", bytes: 412_000, state: "available" }],
          // Mockup line 1049: rx: [['\ud83d\ude0d', 4, true], ['\ud83d\ude4c', 2]].
          reactions: [["\ud83d\ude0d", 4, true], ["\ud83d\ude4c", 2]],
        },
      ],
      ["pixel-kenji", 8, "\u00c7ok g\u00fczel! Did I say that right? \ud83d\ude04"],
      [
        LOCAL_KEY,
        6,
        "Perfect, Kenji \ud83d\udc4f I started a shared itinerary, add your must-sees:",
        { attachments: [{ file: "istanbul-itinerary.pdf", type: "application/pdf", bytes: 1_200_000, state: "available" }] },
      ],
      [LOCAL_KEY, 5, "Who\u2019s bringing the good camera?", { edited: true }],
      // Original carries a highlight-only `mention: true` flag (dropped)
      // plus @mention markup, rendered as plain "@Deniz" text.
      ["pixel-aiko", 4, "@Deniz added the Topkap\u0131 pass to the list, it skips the queue \ud83d\ude4f"],
      ["pixel-kenji", 3, "Camera\u2019s on me. Tiny tripod too."],
      [LOCAL_KEY, 1, "Elif, does the hostel in Karak\u00f6y have a rooftop?", { delivery: "sent" }],
    ],
  },
  voice: {
    // cats[2].chans[0].people + VSTATE, minus the local device and minus
    // `speaking`/`conn`/`bars`, none of which `participantRecord` has a
    // field for (nor a per-person round trip: `conn` names a quality label,
    // not a number). `sinceMs` is a plain, arbitrary but ordered join time,
    // decreasing so the join order matches the mockup's own plain list:
    // Kenji, Deniz (you, wired below between Kenji's and Mert's), Mert, Sofia.
    rooftop: [
      ["pixel-kenji", 40, { via: "direct" }],
      ["pixel-mert", 20, { muted: true, deafened: true, via: "direct" }],
      ["pixel-sofia", 10, { via: "relayed" }],
    ],
  },
};

/** A switcher-only Space: real name and place, one empty channel, nobody's history. */
function pixelMinimalSpace(key, name, owner) {
  return {
    key,
    name,
    owner,
    admins: [],
    avatar: null,
    joinPolicy: "approval",
    historyPolicy: "all_retained",
    members: [owner, LOCAL_KEY],
    roles: [],
    bans: [],
    joinRequests: [],
    categories: [],
    channels: [{ key: "general", category: null, access: open, unread: 0 }],
    messages: {},
    voice: {},
  };
}

const PIXEL_SPACES = [
  PIXEL_TOKYO,
  pixelMinimalSpace("pixel-istanbul", "Istanbul", "pixel-elif"),
  pixelMinimalSpace("pixel-bookclub", "Book Club", "pixel-aiko"),
  pixelMinimalSpace("pixel-homelab", "Home Lab", "pixel-lucas"),
  pixelMinimalSpace("pixel-family", "Family", "pixel-ayse"),
  pixelMinimalSpace("pixel-nightowls", "Night Owls", "pixel-yuki"),
];

const PIXEL_CONTACTS = [
  contact("pixel-kenji", "Kenji Watanabe", null, "Online"),
  contact("pixel-elif", "Elif Y\u0131lmaz", null, "Online"),
  contact("pixel-mert", "Mert Demir", null, "Online"),
  contact("pixel-sofia", "Sofia Mar\u00edn", null, "Online"),
  contact("pixel-aiko", "Aiko Tanaka", null, "Online"),
  contact("pixel-can", "Can \u00d6zt\u00fcrk", null, "Away for 12 min"),
  contact("pixel-lucas", "Lucas Weber", null, "Last synced 2 h ago"),
  contact("pixel-yuki", "Yuki Mori", null, "Last synced yesterday"),
  contact("pixel-ayse", "Ay\u015fe Ayd\u0131n", null, "Online"),
];

// ---------------------------------------------------------------------------
// relay (Relay): docs/design/mockups/relay/index.html -- PEOPLE (line
// ~966), SPACES.TKY (the active Space, line ~1041), ORDER (line ~1221),
// CALL (line ~1229, the #voice roster for TKY's "lounge" channel).
//
// TKY ("Tokyo Crew") is the active Space: it is the mockup's initial
// `state.space`, and CALL's own source comment names it "Tokyo Crew /
// lounge" as the default #voice view. The local/viewer person is "emre"
// (peers: ss "This device", link "you"; CALL: you: true), mapped to
// LOCAL_KEY -- NOT this mockup's own "deniz" (Deniz Y\u0131lmaz), a
// different person, namespaced "relay-deniz" like everyone else.

const RELAY_TKY = {
  key: "relay-tky",
  name: "Tokyo Crew",
  owner: "relay-mika",
  admins: [LOCAL_KEY],
  avatar: { from: "#D4FF00", to: "#7A9900", glyph: "TC", available: true },
  joinPolicy: "approval",
  historyPolicy: "all_retained",
  members: [
    "relay-mika",
    LOCAL_KEY,
    "relay-kenji",
    "relay-aiko",
    "relay-jonas",
    "relay-deniz",
    "relay-lena",
    "relay-sam",
    "relay-hana",
    "relay-omer",
  ],
  roles: [
    {
      key: "organizer",
      name: "Organizer",
      permissions: ["invite", "kick", "manage_channels", "send_message", "view_channel"],
      members: ["relay-mika"],
    },
  ],
  bans: [],
  joinRequests: [],
  categories: [
    ["lobby", "Lobby"],
    ["reunion", "Reunion"],
    ["voice", "Voice"],
  ],
  channels: [
    {
      key: "announcements",
      category: "lobby",
      access: { kind: "announcement", writers: ["role:organizer"] },
      unread: 0,
    },
    {
      key: "general",
      category: "lobby",
      access: open,
      unread: 0,
      topic: "Reunion planning, photos and everything in between",
    },
    { key: "photos", category: "lobby", access: open, unread: 4 },
    {
      key: "organizers",
      category: "lobby",
      access: { kind: "private", grantees: ["role:organizer"] },
      unread: 0,
    },
    { key: "istanbul-plans", category: "reunion", access: open, unread: 2 },
    { key: "flights-and-stays", category: "reunion", access: open, unread: 0 },
    // Relay's own mockup lower-cases every channel name, voice included
    // (line ~1470: `<h1 class="chh-title">lounge</h1>`, `n: "lounge"` /
    // `n: "late-night"` in its own channel list), unlike the other five
    // mockups' "Lounge"/"Late-night". Its own topic (line ~1470): "Drop in
    // any time. Push to talk after midnight, please".
    {
      key: "lounge",
      name: "lounge",
      type: "voice",
      category: "voice",
      access: open,
      topic: "Drop in any time. Push to talk after midnight, please",
    },
    { key: "late-night", name: "late-night", type: "voice", category: "voice", access: open },
  ],
  messages: {
    // SPACES.TKY.groups + the trailing SPACES.TKY.incoming bubble, oldest
    // first. minutesAgo derived straight from the mockup's own 09:02 ->
    // 09:25 clock times (anchored to a "now" one minute after the last
    // bubble), so the spread is real, not invented.
    general: [
      [
        "relay-mika",
        24,
        "Update from Shibuya: the rooftop place has April 12 free, but only if we book today.",
      ],
      [
        "relay-mika",
        23,
        "Sending the view so nobody can say no \ud83d\ude0c",
        { attachments: [{ file: "IMG_4127.JPG", type: "image/jpeg", bytes: 3_100_000, state: "available" }] },
      ],
      [
        "relay-jonas",
        16,
        "Book it. I'll cover the deposit and we settle up after.",
        // relay mockup line ~1069: reacts: [{ e: "🔥", n: 4, mine: true }, { e: "🙏", n: 2 }].
        { reactions: [["🔥", 4, true], ["🙏", 2]] },
      ],
      [
        "relay-deniz",
        12,
        "G\u00fcnayd\u0131n! Before anyone buys flights: Istanbul in October is still warm. Just saying \ud83d\udc40",
        { edited: true },
      ],
      ["relay-deniz", 11, "Ferry wifi is awful today, so if I drop out, blame the Bosphorus."],
      [
        LOCAL_KEY,
        5,
        "Put everything in one doc: dates, flights and Deniz's famous ferry plan.",
        {
          attachments: [
            { file: "reunion-plan-v3.pdf", type: "application/pdf", bytes: 2_400_000, state: "available" },
          ],
        },
      ],
      [
        LOCAL_KEY,
        4,
        "Tokyo in spring, \u0130stanbul in autumn? Hadi bakal\u0131m \ud83d\ude4c",
        { delivery: "sent" },
      ],
      // relay mockup's own `incoming` field (line ~1081), not its log:
      // deniz's "@Emre hadi! Starting a thread in the Istanbul space.
      // Balik-ekmek tour is non-negotiable" plays in as a live event during
      // the mockup's own scripted demo, alongside its own "Deniz is
      // typing..." indicator (line ~1402); at the capture moment it has not
      // arrived yet, so it does not belong in history (P3 visual review).
    ],
  },
  voice: {
    // CALL.people (line ~1229) minus "emre" (LOCAL_KEY, `you: true`) and
    // minus each person's "speaking"/"relay" state label and jitter/loss (no
    // field for any of that in participantRecord): exactly CALL's other
    // three -- mika, aiko, deniz. Kenji is not in CALL and stays out: an
    // earlier draft added him from a less authoritative "In lounge" hint
    // elsewhere (the peers list, the channel item), which made this world
    // show five connected participants where the mockup's own call shows
    // four (found by P5). `sinceMs` is a plain, arbitrary but ordered join
    // time (CALL's own "ms" is each person's round trip, `rttMs` below, not
    // a join time): decreasing so the join order matches the mockup's own
    // plain list, Mika, Emre (you, wired below between Mika's and Aiko's),
    // Aiko, Deniz.
    lounge: [
      ["relay-mika", 40, { via: "direct", rttMs: 22 }],
      ["relay-aiko", 20, { deafened: true, via: "direct", rttMs: 31 }],
      ["relay-deniz", 10, { via: "relayed", rttMs: 148 }],
    ],
  },
};

/** A switcher-only Space: real name and place, one empty channel, nobody's history. `unread` seeds that one channel's `unreadCount` (0 for no switcher dot). */
function relayMinimalSpace(key, name, owner, unread = 0) {
  return {
    key,
    name,
    owner,
    admins: [],
    avatar: null,
    joinPolicy: "approval",
    historyPolicy: "all_retained",
    members: [owner, LOCAL_KEY],
    roles: [],
    bans: [],
    joinRequests: [],
    categories: [],
    channels: [{ key: "general", category: null, access: open, unread }],
    messages: {},
    voice: {},
  };
}

const RELAY_SPACES = [
  RELAY_TKY,
  // relay mockup line ~1103 (SPACES.IST): `unread: 12` -- this Space's own
  // switcher badge (P3 visual review).
  relayMinimalSpace("relay-ist", "Istanbul", "relay-elif", 12),
  // relay mockup line ~1164 (SPACES.NSH): `unread: 1` -- shown as a plain
  // dot here (no field for its own `mention: true`, same honesty rule as
  // night's own unread-only Spaces above).
  relayMinimalSpace("relay-nsh", "Night Shift", "relay-kenji", 1),
  relayMinimalSpace("relay-flb", "Field Lab", "relay-hana"),
];

const RELAY_CONTACTS = [
  contact("relay-mika", "Mika Sato", null, "In lounge"),
  contact("relay-kenji", "Kenji Ito", null, "In lounge"),
  contact("relay-aiko", "Aiko Mori", null, "In lounge"),
  contact("relay-jonas", "Jonas Weber", null, "Working from Berlin"),
  contact("relay-deniz", "Deniz Y\u0131lmaz", null, "On the ferry"),
  contact("relay-lena", "Lena Fischer", null, "Back at 11"),
  contact("relay-sam", "Sam Okafor", null, "Last seen 2 hours ago"),
  contact("relay-hana", "Hana Kim", null, "Last seen yesterday"),
  contact("relay-omer", "\u00d6mer Ayd\u0131n", null, "Last seen 3 days ago"),
  contact("relay-elif", "Elif Demir", null, "In tea-garden"),
];

// ---------------------------------------------------------------------------

/**
 * Every experience's world, by the key `scenarios.mjs`'s `mockup-<exp>-*`
 * branch reads (`MOCKUP_EXPERIENCES[expKey]`): `spaces` (the active Space
 * first), `contacts` (so every member's real name shows, not an account id
 * prefix -- `fixtures/people.mjs`'s own comment explains why that matters),
 * `route` (the active Space's active text channel, for `-chat`) and
 * `voiceRoute` (its voice channel, for `-voice`).
 *
 * `places` (device-local `hub.space-art.v1` overrides, seeded by
 * `previewLook.ts`'s `seedPreviewSpaceArt` before mount) names, by Space key,
 * every Space the mockup itself draws with the Tokyo or Istanbul artwork,
 * read from each mockup's own place/env/img data (cited per experience
 * below). A Space key absent from `places` keeps the store's own default
 * generated place -- every mockup's remaining Spaces are its own bespoke
 * drawn/generated scenes (a distinct hue and seed each, or a distinct SVG
 * scene builder), never a plain re-grade of the two owner photographs, so
 * none of them map to either artwork id, and none of them encode a variant
 * (0-3) our own generated place recognises: seeding them would just fix them
 * to the same variant 0 the store already defaults to.
 *
 * `switcherOrder` lists every one of the experience's Space keys top to
 * bottom exactly as the mockup's own switcher/rail/door column shows them
 * (its own `ORDER` array, or the literal order of its `SPACES` array where
 * it has no separate `ORDER`) -- seeded into that account's Dock document
 * (`previewLook.ts`'s `seedPreviewDock`) so the switcher lists them in the
 * mockup's own order instead of this fixture's own "active Space first"
 * construction order, which for `horizon` alone is not the same sequence.
 */
export const MOCKUP_EXPERIENCES = {
  // sky/index.html: PLACES (line ~1283) draws tokyo/istanbul from the two
  // owner photographs and owls/aurora/harbor from its own per-Space SVG
  // scene; ORDER (line ~1474) is this exact sequence.
  sky: {
    spaces: SKY_SPACES,
    contacts: SKY_CONTACTS,
    activeSpaceKey: "sky-tokyo",
    chatChannelKey: "general",
    voiceChannelKey: "rooftop",
    // Night Owls, Aurora Lab and Harbor Makers: `placeMood`/`placeVariation`
    // (shared/experiences/sky/art/renderPlace.ts) hash a generated place's
    // own `gen:<seed>:<variant>` key, so landing each on the mockup's exact
    // scene (P2-sky's own rule, batch A round item 5) means a seed whose
    // hash gives it, not a mood chosen directly -- verified: `fnv1a32` of
    // each seed below at variant 0 gives `% 16` 0/1/2 (night/aurora/golden)
    // and `(h >>> 2) & 3` 0 (the mockup's own scene, unmirrored, unreseeded).
    places: {
      "sky-tokyo": ART_TOKYO,
      "sky-istanbul": ART_ISTANBUL,
      "sky-owls": { kind: "generated", seed: "night-owls-4", variant: 0 },
      "sky-aurora": { kind: "generated", seed: "aurora-lab-10", variant: 0 },
      "sky-harbor": { kind: "generated", seed: "harbor-makers-24", variant: 0 },
    },
    switcherOrder: ["sky-tokyo", "sky-istanbul", "sky-owls", "sky-aurora", "sky-harbor"],
    // PEOPLE.deniz.name (line ~1314): "Deniz Aydın", not the generic preview
    // profile's bare "Deniz".
    localDisplayName: "Deniz Aydın",
    // Between Aiko's (40) and Lena's (20): the mockup's own plain join order
    // is Aiko, Deniz (you), Lena, Mert (P5-V-4).
    localSinceMinutes: 30,
    // sky mockup line ~1358 (CHANS.tokyo, the "Voice" category's own Rooftop
    // row): people mert (speaking), lena, sam -- this experience's own #chat
    // moment, distinct from its later #voice moment's own VOICE_PEOPLE (line
    // ~1656: aiko, deniz (you), lena, mert) -- sam is only ever in the #chat
    // roster, aiko only ever in the #voice one (P3 visual review).
    idleVoiceRoster: [
      ["sky-mert", 30],
      ["sky-lena", 20],
      ["sky-sam", 10],
    ],
  },
  // night/index.html: SPACES (line ~931) gives tokyo/istanbul `place: "tokyo"
  // | "istanbul"` (the two owner photographs, graded to blue hour) and
  // hubdev/owls/film `place: "drawn"` (its own hue+seed SVG); ORDER (line
  // ~1105) is this exact sequence.
  night: {
    spaces: NIGHT_SPACES,
    contacts: NIGHT_CONTACTS,
    activeSpaceKey: "night-tokyo",
    chatChannelKey: "general",
    voiceChannelKey: "lounge",
    places: { "night-tokyo": ART_TOKYO, "night-istanbul": ART_ISTANBUL },
    switcherOrder: ["night-tokyo", "night-istanbul", "night-hubdev-14", "night-owls-3", "night-film-2"],
    // PEOPLE.arda.name (line ~911): "Arda Demir", the mockup's own local
    // viewer, not the generic preview profile's "Deniz".
    localDisplayName: "Arda Demir",
    // Highest of the four: the mockup's own riders array puts arda (you)
    // first (line ~983).
    localSinceMinutes: 40,
    // vfoot__ptt (line ~1349): "Push to talk V ... hold to speak, you are
    // muted" -- this mockup's own voice panel shows push to talk already on.
    localPushToTalk: true,
    // night mockup line ~953 (SPACES.tokyo.cats, the "Voice" category's own
    // Lounge row): riders mira, kenji, selin -- this experience's own #chat
    // moment, before arda (you) has joined and after deniz/lucas have left
    // (that later #voice moment's own different VSTATE riders, wired into
    // `voice.lounge` above). Order matches the mockup's own array order.
    idleVoiceRoster: [
      ["night-mira-27", 30],
      ["night-kenji-8", 20],
      ["night-selin-10", 10],
    ],
  },
  // lens/index.html: PLACES (line ~810) draws tokyo/istanbul from the two
  // owner photographs and fjord/night/kiln from their own generated SVG
  // scene; ORDER (line ~973) is this exact sequence.
  lens: {
    spaces: LENS_SPACES,
    contacts: LENS_CONTACTS,
    activeSpaceKey: "lens-tokyo",
    chatChannelKey: "trip-planning",
    voiceChannelKey: "lounge",
    places: { "lens-tokyo": ART_TOKYO, "lens-istanbul": ART_ISTANBUL },
    switcherOrder: ["lens-tokyo", "lens-istanbul", "lens-fjord", "lens-night", "lens-kiln"],
    // PEOPLE.deniz.name (line ~826): "Deniz Aydın".
    localDisplayName: "Deniz Aydın",
    // Lowest of the four: the mockup's own plain list puts Deniz (you) last
    // (Mei, Aiko, Emre, Deniz -- P5-V-4).
    localSinceMinutes: 10,
    // The field's own value (line ~1199): "Microphone (Realtek)" -- the
    // preview's own default input device, made an explicit choice rather
    // than an accidental default.
    localInputDeviceId: "{0.0.1.00000000}.{realtek-mic}",
  },
  // horizon/index.html: ENV_SCENES (line ~1072) draws tokyo/istanbul from the
  // two owner photographs; kernel/synth/trail get their own drawn scene, and
  // owls/family reuse a mirrored, heavily colour-graded copy of the tokyo/
  // istanbul photograph respectively (its own CSS filter, not a plain
  // re-grade) to read as a distinct place, which the store's own two-id
  // artwork choice cannot reproduce, so both stay generated like the rest.
  // Its own SPACES array (line ~923) is this exact switcher order -- unlike
  // every other experience here, it does not put the active Space (tokyo)
  // first.
  horizon: {
    spaces: HORIZON_SPACES,
    contacts: HORIZON_CONTACTS,
    activeSpaceKey: "horizon-tokyo",
    chatChannelKey: "general",
    voiceChannelKey: "lounge",
    places: { "horizon-tokyo": ART_TOKYO, "horizon-istanbul": ART_ISTANBUL },
    switcherOrder: [
      "horizon-kernel",
      "horizon-owls",
      "horizon-tokyo",
      "horizon-istanbul",
      "horizon-synth",
      "horizon-trail",
      "horizon-family",
    ],
    // PEOPLE.emre.name (line ~893): "Emre Kaya", the mockup's own "You".
    localDisplayName: "Emre Kaya",
    // Between Aiko's (30) and Mateo's (10): the mockup's own `joined` order
    // is Lena, Aiko, Emre (you), Mateo.
    localSinceMinutes: 20,
    // horizon mockup line ~946 (SPACES.tokyo.cats, the "Voice" category's own
    // Lounge row): people aiko (speaking), kenji, lena (muted) -- this
    // experience's own #chat moment, distinct from its later #voice moment's
    // own `voice.riders` (lena, aiko, mateo) -- kenji is only ever in the
    // #chat roster, mateo only ever in the #voice one (P3 visual review).
    idleVoiceRoster: [
      ["horizon-aiko", 30],
      ["horizon-kenji", 20],
      ["horizon-lena", 10],
    ],
  },
  // pixel/index.html: SPACES (line ~1019) marks only tokyo/istanbul
  // `img: true` (the two owner photographs); bookclub/homelab/family/
  // nightowls fall back to placeArt's own generated grid. Its own array
  // order (read by BAR_ITEMS, line ~1189) is this exact sequence.
  pixel: {
    spaces: PIXEL_SPACES,
    contacts: PIXEL_CONTACTS,
    activeSpaceKey: "pixel-tokyo",
    chatChannelKey: "general",
    voiceChannelKey: "rooftop",
    places: { "pixel-tokyo": ART_TOKYO, "pixel-istanbul": ART_ISTANBUL },
    switcherOrder: [
      "pixel-tokyo",
      "pixel-istanbul",
      "pixel-bookclub",
      "pixel-homelab",
      "pixel-family",
      "pixel-nightowls",
    ],
    // PEOPLE.deniz.name (line ~847): "Deniz Aydın".
    localDisplayName: "Deniz Aydın",
    // Between Kenji's (40) and Mert's (20): the mockup's own plain list is
    // Kenji, Deniz (you), Mert, Sofia.
    localSinceMinutes: 30,
  },
  // relay/index.html: SPACES.TKY/IST (line ~1042) use the two owner
  // photographs (`art: url(...)`); NSH/FLB use their own generated cover
  // (`coverNight()`/`coverField()`). ORDER (line ~1221) is this exact
  // sequence.
  relay: {
    spaces: RELAY_SPACES,
    contacts: RELAY_CONTACTS,
    activeSpaceKey: "relay-tky",
    chatChannelKey: "general",
    voiceChannelKey: "lounge",
    // NSH/FLB (relay/art/renderPlace.ts): a "generated" place's archetype and
    // accentHue come from `derivePlace`'s own hash of `seed`+`variant`
    // (shared/ui/art/placeModel.ts), then renderPlace.ts's own `schemeIndex`
    // buckets accentHue into one of its three night or two field colour
    // schemes -- so landing a specific scheme, like a Space's line colour
    // (fixtures/mockups.mjs's own night entry below), means search-picking a
    // seed/variant pair whose hash lands there, not choosing a scheme
    // directly. Both land on scheme 0, each renderer's first (the mockup's
    // own Night Shift purple-sky-and-lavender-moon poster; its own Field Lab
    // dark-ground-cream-contours poster).
    places: {
      "relay-tky": ART_TOKYO,
      "relay-ist": ART_ISTANBUL,
      "relay-nsh": { kind: "generated", seed: "relay-nsh", variant: 1 },
      "relay-flb": { kind: "generated", seed: "relay-flb", variant: 0 },
    },
    switcherOrder: ["relay-tky", "relay-ist", "relay-nsh", "relay-flb"],
    // PEOPLE.emre.name (line ~967): "Emre Kaya", the mockup's own local
    // viewer.
    localDisplayName: "Emre Kaya",
    // Between Mika's (40) and Aiko's (20): the mockup's own plain list is
    // Mika, Emre (you), Aiko, Deniz.
    localSinceMinutes: 30,
    // relay mockup line ~1056 (SPACES.TKY, the "lounge" voice row): people
    // mika (speaking), kenji (muted), aiko -- this experience's own #chat
    // moment, distinct from its later #voice moment's own roster (mika,
    // aiko, deniz) -- kenji is only ever in the #chat roster, deniz only
    // ever in the #voice one (P3 visual review).
    idleVoiceRoster: [
      ["relay-mika", 30],
      ["relay-kenji", 20],
      ["relay-aiko", 10],
    ],
  },
};

export const MOCKUP_EXPERIENCE_KEYS = Object.keys(MOCKUP_EXPERIENCES);
