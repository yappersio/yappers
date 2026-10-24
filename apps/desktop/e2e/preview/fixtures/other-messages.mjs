// Channel history for every Space but Tokyo Crew, in the same
// `[author, minutesAgo, text, extra]` shape as `tokyo-messages.mjs`.

const crashLog = {
  file: "hub-desktop-crash.log",
  type: "text/plain",
  bytes: 48_211,
  state: "not_downloaded",
};
const releaseNotes = {
  file: "release-notes-0.9.md",
  type: "text/markdown",
  bytes: 6_402,
  state: "available",
};
const bosphorus = {
  file: "bosphorus-sunset.jpg",
  type: "image/jpeg",
  bytes: 3_118_004,
  state: "not_downloaded",
};
const poster = {
  file: "in-the-mood-for-love-poster.jpg",
  type: "image/jpeg",
  bytes: 912_330,
  state: "pending",
};

export const ISTANBUL_MESSAGES = {
  genel: [
    ["elif", 2200, "Herkese merhaba! Welcome to the Istanbul Space"],
    ["mert", 2190, "Selam!"],
    ["elif", 1900, "Bu hafta sonu Kad\u0131k\u00f6y'de bulu\u015fal\u0131m m\u0131?"],
    ["deniz", 1890, "Olur, Moda sahilinde \u00e7ay?"],
    ["mert", 1880, "tea by the sea, classic"],
    ["elif", 1500, null, { attachments: [bosphorus] }],
    ["elif", 1499, "Last night from the ferry"],
    ["deniz", 1490, "Harika, the colors!"],
    ["mert", 400, "Anyone know a good place for kokore\u00e7 near Be\u015fikta\u015f?"],
    ["elif", 380, "Ask Deniz, he has opinions"],
    ["deniz", 360, "Strong opinions. I'll send a list"],
  ],
  etkinlikler: [
    ["elif", 5000, "Film night at Beyoglu Sinemasi, Friday 20:00"],
    ["deniz", 4900, "I'm in"],
    ["mert", 3000, "Concert at Zorlu next month, tickets on sale Monday"],
  ],
};

export const HUB_DEV_MESSAGES = {
  dev: [
    ["ada", 3000, "Gossip fetch is merged. Please rebase your branches"],
    ["yusuf", 2990, "Rebased. One conflict in the scoped room projection, resolved"],
    ["ada", 2600, null, { content: "keyPending" }],
    ["sam", 2400, "First time here. Is there a good first issue for the desktop app?"],
    ["ada", 2390, "Welcome Sam! The voice panel keyboard shortcuts could use love"],
    ["deniz", 2380, "I can pair with you on that, ping me"],
    ["yusuf", 1800, "CI is green on Windows again"],
    ["ada", 1790, "Finally. What was it?"],
    ["yusuf", 1785, "A path length limit in the fixture folder, of course"],
    ["deniz", 900, "Voice relay fallback works end to end on my machine"],
    ["ada", 890, "Nice. Latency?"],
    ["deniz", 880, "Around 60ms through the EU relay, direct is 12ms"],
    ["sam", 600, "Opened a PR for the push-to-talk key picker"],
    ["ada", 590, "Reviewing now"],
    ["ada", 400, "Left some comments, mostly naming"],
    ["sam", 380, "Thanks, fixing"],
    ["yusuf", 60, "Tagging 0.9.0-rc1 tonight unless someone objects"],
    ["deniz", 40, "No objections from me", { delivery: "sent" }],
  ],
  releases: [
    ["yusuf", 8000, "0.8.0 is out: scoped Spaces, roles, channel access"],
    ["yusuf", 3000, "0.8.1: fixes the attachment export dialog on Windows"],
    ["yusuf", 30, "0.9.0-rc1 is up for testing", { attachments: [releaseNotes], pinned: true }],
  ],
  bugs: [
    ["sam", 1200, "Crash when leaving a voice channel while muted", { attachments: [crashLog] }],
    ["ada", 1190, "Can you reproduce on the rc?"],
    ["sam", 1100, "Not anymore, looks fixed"],
    ["yusuf", 1000, "Closing it then"],
  ],
  maintainers: [
    ["ada", 5000, "Private channel for release coordination"],
    ["yusuf", 4990, "Signing keys rotated, new fingerprints in the vault"],
  ],
};

export const NIGHT_OWLS_MESSAGES = {
  "late-night": [
    ["mert", 300, "Anyone else awake?"],
    ["deniz", 290, "Always"],
    ["mert", 280, "Radio is live in the voice channel, lo-fi and rain sounds"],
    ["sofia", 250, null, { content: "contentPending" }],
    ["sofia", 240, "Joining in a bit"],
    ["mert", 200, "Tonight's theme is city pop"],
    ["deniz", 190, "Mariya Takeuchi or riot"],
    ["mert", 185, "Plastic Love is queued, relax"],
  ],
};

export const FILM_CLUB_MESSAGES = {
  announcements: [
    ["lina", 7000, "This month's theme: Wong Kar-wai"],
    ["lina", 200, "Friday: In the Mood for Love, 21:00, voice channel opens at 20:45"],
  ],
  watchlist: [
    ["lina", 3000, "Upcoming: Chungking Express, Fallen Angels, 2046"],
    ["sofia", 2900, "Can we squeeze in Happy Together?"],
    ["lina", 2890, "Added it"],
    ["lina", 400, null, { attachments: [poster] }],
    ["mert", 380, "That poster is art"],
  ],
  reviews: [
    ["sofia", 2000, "Chungking Express: 5/5, I want to live in that snack bar"],
    ["deniz", 1900, "4/5. California Dreamin' is now stuck in my head forever"],
    ["mert", 1800, "5/5, Faye is my spirit animal"],
    ["lina", 1700, "Collecting these for the newsletter, thank you all"],
    ["lina-copy", 90, "New account, same Lina. Can someone make me an admin again?"],
  ],
};
