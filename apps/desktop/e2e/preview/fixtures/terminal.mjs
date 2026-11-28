import { accountId } from "../ids.mjs";
import { LOCAL_KEY } from "./people.mjs";

const people = [
  ["aiko", "Aiko Tanaka"], ["kenji", "Kenji Mori"], ["lena", "Lena Vogel"],
  ["maya", "Maya Chen"], ["selin", "Selin Kaya"], ["owen", "Owen Reed"],
];
const person = key => `terminal-${key}`;
const roster = [LOCAL_KEY, ...people.map(([key]) => person(key))];
const names = ["Tokyo Crew", "Istanbul", "Home Lab", "Night Owls", "Design Club", "Book Club",
  "Analog", "Garden", "Field Notes", "Synth Club", "Sunday", "Workshop"];
const spaces = names.map((name, index) => ({
  key: `terminal-${name.toLowerCase().replaceAll(" ", "-")}`, name, owner: LOCAL_KEY,
  admins: [person("aiko")], avatar: null, joinPolicy: "approval", historyPolicy: "all_retained",
  members: index === 0 ? roster : [LOCAL_KEY], roles: [], bans: [], joinRequests: [], categories: [],
  channels: [{ key: "general", access: { kind: "open" }, unread: 0 }], messages: {}, voice: {},
}));
Object.assign(spaces[0], {
  presence: { rest: { online: false, seenMinutes: 45 }, people: Object.fromEntries(
    ["aiko", "kenji", "lena", "maya"].map(key => [person(key), { online: true, link: null }]),
  ) },
  roles: [{ key: "designer", name: "Designer", color: 0x3498db, permissions: ["view_channel", "send_message"],
    members: [person("maya")] }],
  categories: [["general", "General"], ["weekend", "Weekend"], ["voice", "Voice"]],
  channels: [
    { key: "welcome", category: "general", access: { kind: "open" }, unread: 0 },
    { key: "general", category: "general", access: { kind: "open" }, unread: 0,
      topic: "Weekend plans and everything in between." },
    { key: "rooftop-plans", category: "weekend", access: { kind: "open" }, unread: 2 },
    { key: "photos", category: "weekend", access: { kind: "open" }, unread: 0 },
    { key: "lounge", name: "Lounge", type: "voice", category: "voice", access: { kind: "open" } },
  ],
  messages: { general: [
    [person("aiko"), 8, "Rooftop on Saturday? Let’s meet at the ferry a little before sunset."],
    [person("kenji"), 5, "Made a packing list. Keeping it simple.\n\n```text\n# Saturday\n- Camera + spare batteries\n- A warm jacket\n- Something good to listen to\n```"],
    [person("maya"), 3, "I’ll bring the snacks. See you by the ferry!"],
    [LOCAL_KEY, 2, "Ben hazırım. I’ll bring the spare mic. See you on Saturday."],
  ] },
  voice: { lounge: [
    [person("aiko"), 40, { via: "direct" }],
    [person("kenji"), 30, { via: "direct" }],
    [person("lena"), 20, { muted: true, via: "direct" }],
  ] },
});

export const TERMINAL_MOCKUP = {
  spaces,
  contacts: people.map(([key, displayName]) => ({
    accountId: accountId(person(key)), state: "accepted", requestId: null,
    canAccept: false, canIgnore: false, canBlock: true,
    profile: { displayName, about: null, status: null, hasAvatar: false,
      photoHash: null, banner: null, automated: false, revision: 1 },
  })),
  activeSpaceKey: spaces[0].key, chatChannelKey: "general", voiceChannelKey: "lounge",
  places: Object.fromEntries(spaces.map(space => [space.key, null])),
  switcherOrder: spaces.map(space => space.key), localDisplayName: "Deniz Aydın",
  localSinceMinutes: 10, voiceIdle: false,
  idleVoiceRoster: [[person("aiko"), 40], [person("kenji"), 30], [person("lena"), 20]],
};
