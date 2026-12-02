// The link-map worlds (test round 1, the peer link maps): a Space whose
// presence is scripted rather than derived, so every look's map can be shot
// in the states that matter -- a mixed direct, relayed and unlinked Space
// (`link-map-mixed`), a Space with nobody reachable (`link-map-alone`), a
// crowd of fifty with long and international names (`link-map-crowd`) -- and
// a voice call that also holds the reader's other device
// (`link-map-voice`, built in scenarios.mjs).
//
// A Space's `presence` script names, per person key, whether the member is
// online and the link of this device's live session with it (`null` for an
// online member without one); `rest` answers for every member the script
// does not name. Nothing else about the Space changes.

import { accountId } from "../ids.mjs";
import { CROWD_PEOPLE } from "./crowd.mjs";
import { LOCAL_KEY } from "./people.mjs";

const open = { kind: "open" };

/** Tokyo Crew: three direct sessions, one relayed, one member online with none, one offline. */
export const MIXED_PRESENCE = {
  rest: { online: false, seenMinutes: 45 },
  people: {
    aiko: { online: true, link: { path: "direct", rttMs: 37 } },
    kenji: { online: true, link: { path: "direct", rttMs: 15 } },
    elif: { online: true, link: { path: "direct", rttMs: 78 } },
    sofia: { online: true, link: { path: "relayed", rttMs: 140 } },
    mert: { online: true, link: null },
  },
};

/** Tokyo Crew: nobody but the reader is reachable. */
export const ALONE_PRESENCE = { rest: { online: false, seenMinutes: 45 }, people: {} };

/** Tokyo Crew with one of each shared activity, for the activity-status world. */
export const ACTIVITY_PRESENCE = {
  rest: { online: false, seenMinutes: 45 },
  people: {
    aiko: {
      online: true,
      link: { path: "direct", rttMs: 37 },
      activity: { kind: "playing", name: "Counter-Strike 2" },
    },
    kenji: {
      online: true,
      link: { path: "direct", rttMs: 15 },
      activity: { kind: "using", name: "Visual Studio Code" },
    },
    elif: {
      online: true,
      link: { path: "relayed", rttMs: 78 },
      activity: { kind: "listening", name: "Midnight City" },
    },
    mert: { online: true, link: null },
  },
};

/** First names that do not fit a label, in scripts that take different widths. */
const STRESS_NAMES = [
  "Maximilian-Alexander Featherstonehaugh",
  "H\u00fcsn\u00fc Karaa\u011fa\u00e7l\u0131o\u011flu",
  "\u6771\u4eac\u592a\u90ce \u5c71\u7530",
  "\u00c6gir \u00de\u00f3rsd\u00f3ttir",
];

const STRESS_KEYS = STRESS_NAMES.map((_name, index) => `link-map-stress-${index}`);
const PLAIN_KEYS = Array.from({ length: 5 }, (_unused, index) => `link-map-member-${index}`);

/** The fifty: the forty international crowd names, four stress names, five nameless members and the reader. */
const FIFTY_KEYS = [...CROWD_PEOPLE.map((person) => person.key), ...STRESS_KEYS, ...PLAIN_KEYS];

/** Who is online over which path: 12 direct, 4 relayed, 18 online with no session; 15 are offline (49 others). */
const FIFTY_PEOPLE = Object.fromEntries(
  FIFTY_KEYS.map((key, index) => {
    if (index < 12) return [key, { online: true, link: { path: "direct", rttMs: 9 + index * 7 } }];
    if (index < 16) return [key, { online: true, link: { path: "relayed", rttMs: 96 + index * 11 } }];
    if (index < 34) return [key, { online: true, link: null }];
    return [key, { online: false }];
  }),
);

export const FIFTY_SPACE = {
  key: "link-map-fifty",
  name: "Fifty Friends",
  owner: CROWD_PEOPLE[0].key,
  admins: [CROWD_PEOPLE[1].key],
  avatar: null,
  joinPolicy: "open",
  historyPolicy: "all_retained",
  members: [...FIFTY_KEYS, LOCAL_KEY],
  roles: [],
  bans: [],
  joinRequests: [],
  categories: [],
  channels: [{ key: "general", category: null, access: open, unread: 0 }],
  messages: { general: [[CROWD_PEOPLE[0].key, 5, "Welcome to Fifty Friends"]] },
  voice: {},
  presence: { rest: { online: false, seenMinutes: 90 }, people: FIFTY_PEOPLE },
};

/** The fifty's friends (as the snapshot's contacts), so a member shows the name it has, not an id prefix. */
export const FIFTY_CONTACTS = [...CROWD_PEOPLE.map((person) => person.displayName), ...STRESS_NAMES].map(
  (displayName, index) => ({
    accountId: accountId(FIFTY_KEYS[index]),
    state: "accepted",
    requestId: null,
    canAccept: false,
    canIgnore: false,
    canBlock: true,
    profile: { displayName, about: null, status: null, hasAvatar: false,
      photoHash: null, banner: null, automated: false, revision: 1 },
  }),
);

/**
 * The Space specs of a link-map world: `base` with Tokyo Crew's presence
 * scripted, or the fifty added; `null` for any other scenario.
 */
export function linkMapSpaces(scenario, base) {
  const scripted = (presence) =>
    base.map((spec) => (spec.key === "tokyo" ? { ...spec, presence } : spec));
  switch (scenario) {
    case "link-map-mixed":
    // The call's tiles read their round trips from the same presence.
    case "voice-paths":
      return scripted(MIXED_PRESENCE);
    case "link-map-alone":
      return scripted(ALONE_PRESENCE);
    case "link-map-crowd":
      return [...base, FIFTY_SPACE];
    case "activity-status":
      return scripted(ACTIVITY_PRESENCE);
    case "link-map-voice":
      return base;
    default:
      return null;
  }
}
