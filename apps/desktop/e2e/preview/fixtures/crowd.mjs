// A stress-test population, generated from labels rather than hand-written
// like fixtures/spaces.mjs and fixtures/people.mjs: 30 Spaces (including
// Book Club and Aile), 40 people with international names, a 500-member
// Space, and 600-message channels with edits, deletions, an attachment
// mid-transfer, attachments with long bidi names, and messages in English
// and Turkish with emoji and very long words. A scenario opts in with
// `buildPreviewWorld(scenario, { crowd: true })`; every id stays derived
// from a label and every timestamp stays relative to the fixtures' base
// time, like the hand-written fixtures. Non-ASCII text is written as
// `\uXXXX` escapes throughout, matching fixtures/people.mjs and
// fixtures/direct.mjs, so this file's own bytes stay ASCII. The local
// account (`LOCAL_KEY`) is a member of every crowd Space, exactly like
// every hand-written one in fixtures/spaces.mjs, so these Spaces actually
// show up for it.

import { LOCAL_KEY } from "./people.mjs";

const open = { kind: "open" };

/** First names across the eight cultures the brief asks for, five each. */
const GIVEN_NAMES = {
  tr: ["Zeynep", "Mustafa", "Elif", "Emre", "Bur\u00e7in"],
  ja: ["Haruto", "Sakura", "Yui", "S\u014dta", "Rin"],
  de: ["Matthias", "Annika", "Lukas", "Frieda", "Jonas"],
  pt: ["Mariana", "Rodrigo", "Ines", "Tiago", "Beatriz"],
  es: ["Sof\u00eda", "Mateo", "Valentina", "Diego", "Camila"],
  ng: ["Chidinma", "Oluwaseun", "Ngozi", "Emeka", "Folake"],
  ko: ["Ji-hoon", "Seo-yeon", "Min-jun", "Ha-eun", "Do-yun"],
  en: ["Priya", "Marcus", "Freya", "Theo", "Nadia"],
};

const SURNAMES = {
  tr: "\u00c7elik",
  ja: "Watanabe",
  de: "Hoffmann",
  pt: "Costa",
  es: "Herrera",
  ng: "Adeyemi",
  ko: "Kim",
  en: "Bennett",
};

/** Forty crowd-only person keys (do not collide with fixtures/people.mjs's keys); a display name for flavor only, since Space membership needs no profile. */
export const CROWD_PEOPLE = Object.entries(GIVEN_NAMES).flatMap(([culture, names]) =>
  names.map((given, index) => ({
    key: `crowd-${culture}-${index}`,
    displayName: `${given} ${SURNAMES[culture]}`,
  })),
);

const CROWD_MEMBER_KEYS = CROWD_PEOPLE.map((person) => person.key);

function pick(list, index) {
  return list[index % list.length];
}

const SAMPLE_MESSAGES_EN = [
  "Running a bit late, be there in ten",
  "Can everyone see the updated schedule?",
  "Thanks for pushing that fix, tests are green now",
  "Anyone free for a quick sync this afternoon?",
  "Uploading the notes from today's meeting",
  "That's the longest supercalifragilisticexpialidocious-style word I have seen in a changelog",
  "Great turnout this week \u{1F389}",
  "Let's revisit this once the numbers settle \u{1F4CA}",
];

const SAMPLE_MESSAGES_TR = [
  "Birazdan geliyorum, on dakikaya oraday\u0131m",
  "G\u00fcncellenen program\u0131 herkes g\u00f6rebiliyor mu?",
  "D\u00fczeltme i\u00e7in te\u015fekk\u00fcrler, testler ye\u015fil \u015fimdi",
  "\u00d6\u011fleden sonra k\u0131sa bir g\u00f6r\u00fc\u015fme i\u00e7in uygun olan var m\u0131?",
  "Bug\u00fcnk\u00fc toplant\u0131n\u0131n notlar\u0131n\u0131 y\u00fckl\u00fcyorum",
  "Bu de\u011fi\u015fiklik g\u00fcnl\u00fc\u011f\u00fcndeki en uzun kelime herhalde: gorbalarosszorulhatatlansagoskodasait",
  "Bu hafta kat\u0131l\u0131m \u00e7ok iyiydi \u{1F389}",
  "Say\u0131lar oturunca tekrar bakal\u0131m \u{1F4CA}",
];

/** A long bidi (Arabic + Latin) file name, for the attachment-name rendering check. */
function bidiFileName(index) {
  return `\u0631\u062d\u0644\u0629_\u0625\u0633\u0637\u0646\u0628\u0648\u0644_${2020 + (index % 6)}_export.zip`;
}

/** 600 `[author, minutesAgo, text, extra]` entries: edits every 17th, deletions every 23rd, a mid-transfer or long-named attachment every 11th, alternating English and Turkish. */
function crowdMessages(count) {
  const entries = [];
  for (let index = 0; index < count; index += 1) {
    const author = pick(CROWD_MEMBER_KEYS, index);
    const minutes = (count - index) * 3 + 1;
    const turkish = index % 2 === 1;
    const text = turkish ? pick(SAMPLE_MESSAGES_TR, index) : pick(SAMPLE_MESSAGES_EN, index);
    const extra = {};
    if (index % 17 === 0) extra.edited = true;
    if (index % 23 === 0) {
      extra.content = "deleted";
    } else if (index % 11 === 0) {
      extra.attachments = [
        index % 22 === 0
          ? { file: bidiFileName(index), type: "application/zip", bytes: 5_242_880 + index, state: "pending" }
          : { file: `notes-${index}.txt`, type: "text/plain", bytes: 512 + index, state: "available" },
      ];
    }
    entries.push([author, minutes, text, extra]);
  }
  return entries;
}

/** One 600-message channel, `key`'s history for `buildSpaceState`. */
function crowdChannelMessages(key) {
  return { [key]: crowdMessages(600) };
}

/**
 * The generic crowd Spaces' names: long and mixed English and Turkish (THEME2's many-Spaces
 * dock test, decision 2026-09-29), so every look's switcher meets names that cannot fit.
 */
const CROWD_SPACE_NAMES = [
  "Weekend Mountain Hiking and Photography Club",
  "\u00c7ok Uzun \u0130simli Bir Topluluk Alan\u0131 Deneme",
  "Istanbul Frontend Developers Meetup Group",
  "Ankara K\u00fclt\u00fcr ve Sanat Payla\u015f\u0131m A\u011f\u0131",
  "Late Night Synthwave Listening Sessions",
  "Boardgame Evenings at the Corner Caf\u00e9",
  "Open Source Rust Contributors Worldwide",
  "Kad\u0131k\u00f6y Bisiklet Turlar\u0131 ve Kamp Ekibi",
  "Family Recipes and Sunday Dinner Planning",
  "Photography Critique Circle for Beginners",
  "Remote Workers Coffee Break Corner",
  "\u00dcniversite Mezunlar\u0131 Kariyer Dan\u0131\u015fma Grubu",
  "Indie Game Jam Team Alpha Centauri",
  "Neighbourhood Garden and Compost Volunteers",
  "Classic Film Noir Appreciation Society",
  "Marathon Training Plan Accountability Group",
  "Karadeniz Yayla Festivali Organizasyon Komitesi",
  "Tabletop Role Playing Campaign Thursdays",
  "Language Exchange: Turkish, Japanese, German",
  "Home Studio Recording and Mixing Tips",
  "Mahalle Kom\u015fular\u0131 Dayan\u0131\u015fma A\u011f\u0131",
  "Startup Founders Morning Standup Circle",
  "Vintage Mechanical Keyboard Collectors",
  "Astronomy Night Sky Observation Crew",
  "Grandparents Photo Sharing and Stories",
  "Deep Sea Diving Trip Planning 2027",
  "Hafta Sonu Kahvalt\u0131 ve Sohbet Bulu\u015fmas\u0131",
];

/** Twenty-seven generic crowd Spaces, five to twelve members each (plus the local account), and the two named ones below and the 500-member Space (thirty in total). */
function genericCrowdSpaces() {
  const spaces = [];
  for (let index = 0; index < 27; index += 1) {
    const memberCount = 5 + (index % 8);
    const members = Array.from({ length: memberCount }, (_unused, offset) =>
      pick(CROWD_MEMBER_KEYS, index + offset),
    );
    spaces.push({
      key: `crowd-space-${index}`,
      name: CROWD_SPACE_NAMES[index],
      owner: members[0],
      admins: [],
      avatar: null,
      joinPolicy: "open",
      historyPolicy: "all_retained",
      members: [...new Set([...members, LOCAL_KEY])],
      roles: [],
      bans: [],
      joinRequests: [],
      categories: [],
      channels: [{ key: "general", category: null, access: open, unread: index % 4 }],
      messages: { general: [[members[0], 5, `Welcome to ${CROWD_SPACE_NAMES[index]}`]] },
      voice: {},
    });
  }
  return spaces;
}

const BOOK_CLUB_CROWD = {
  key: "crowd-book-club",
  name: "Book Club",
  owner: CROWD_MEMBER_KEYS[0],
  admins: [],
  avatar: { from: "#11998e", to: "#38ef7d", glyph: "BC", available: true },
  joinPolicy: "open",
  historyPolicy: "all_retained",
  members: [...CROWD_MEMBER_KEYS.slice(0, 12), LOCAL_KEY],
  roles: [],
  bans: [],
  joinRequests: [],
  categories: [],
  channels: [{ key: "this-month", category: null, access: open, unread: 1 }],
  messages: { "this-month": [[CROWD_MEMBER_KEYS[1], 40, "This month: Kitchen, by Banana Yoshimoto"]] },
  voice: {},
};

/** "Aile" (Turkish for "family"): a small, mostly-Turkish crowd Space. */
const AILE_CROWD = {
  key: "crowd-aile",
  name: "Aile",
  owner: CROWD_MEMBER_KEYS[2],
  admins: [CROWD_MEMBER_KEYS[3]],
  avatar: null,
  joinPolicy: "invite_only",
  historyPolicy: "all_retained",
  members: [...CROWD_MEMBER_KEYS.slice(2, 9), LOCAL_KEY],
  roles: [],
  bans: [],
  joinRequests: [],
  categories: [],
  channels: [{ key: "sohbet", category: null, access: open, unread: 2 }],
  messages: { sohbet: [[CROWD_MEMBER_KEYS[2], 15, "Pazar g\u00fcn\u00fc kim geliyor?"]] },
  voice: {},
};

/** The 500-member Space (padded past the 40 named crowd people and the local account with numbered-only member keys, exactly like a real Space full of accounts that are nobody's friend). */
const LARGE_SPACE_CROWD = {
  key: "crowd-large-space",
  name: "Five Hundred",
  owner: CROWD_MEMBER_KEYS[0],
  admins: CROWD_MEMBER_KEYS.slice(1, 4),
  avatar: null,
  joinPolicy: "approval",
  historyPolicy: "all_retained",
  members: [
    ...CROWD_MEMBER_KEYS,
    LOCAL_KEY,
    ...Array.from({ length: 459 }, (_unused, index) => `crowd-large-member-${index}`),
  ],
  roles: [
    {
      key: "member",
      name: "Member",
      permissions: ["send_message", "view_channel"],
      members: CROWD_MEMBER_KEYS.slice(0, 20),
    },
  ],
  bans: [],
  joinRequests: [],
  categories: [["general", "General"]],
  channels: [{ key: "general", category: "general", access: open, unread: 0 }],
  messages: crowdChannelMessages("general"),
  voice: {},
};

/** Every crowd Space: 27 generic plus Book Club, Aile and the 500-member Space -- 30 in total. */
export const CROWD_SPACES = [...genericCrowdSpaces(), BOOK_CLUB_CROWD, AILE_CROWD, LARGE_SPACE_CROWD];
