// The local account and the people around it: friends (the snapshot's
// contacts, which is where every surface reads a display name from), a
// pending request, a blocked account, and Space members who are nobody's
// friend and so show as an account id prefix.

import { accountId, deviceId, hexId, minutesAgo } from "../ids.mjs";
import { PHOTO_SPECS, bytesToBase64, photoPng } from "./avatars.mjs";

export const LOCAL_KEY = "deniz";

/** Every person the fixtures name, by key. `friend` is the contact state the local account holds with them. */
const PEOPLE = {
  deniz: {
    displayName: "Deniz",
    about: "Building Yappers. Tea over coffee.",
    status: null,
    friend: null,
  },
  aiko: {
    displayName: "Aiko Tanaka",
    about: "Tokyo native, ramen critic, trip organizer",
    status: null,
    friend: "accepted",
    // C25: a banner every look draws: any catalog image shows in any look.
    banner: "sky-istanbul",
  },
  kenji: {
    displayName: "Kenji Sato",
    about: "Photographer. Mostly film.",
    status: "Out shooting",
    friend: "accepted",
    banner: "horizon-region-anatolia",
  },
  elif: {
    displayName: "Elif Y\u0131ld\u0131z",
    about: "Istanbul to Tokyo, one noodle at a time",
    status: null,
    friend: "accepted",
    banner: "relay-abstract-03",
  },
  mert: {
    displayName: "Mert Kaya",
    about: "Night owl, radio nerd",
    status: null,
    friend: "accepted",
  },
  sofia: {
    displayName: "Sofia Rossi",
    about: "Product designer",
    status: "Sketching a new idea",
    friend: "accepted",
  },
  ada: {
    displayName: "Ada Park",
    about: "Distributed systems, mostly Rust",
    status: "Reviewing PRs",
    friend: "accepted",
  },
  lina: {
    displayName: "Lina Haddad",
    about: "Film club host. Subtitles always.",
    status: null,
    friend: "accepted",
  },
  yusuf: {
    displayName: "Yusuf Demir",
    about: "Release manager",
    status: null,
    friend: "accepted",
  },
  sam: {
    displayName: "Sam Carter",
    about: "Met you at the Rust meetup",
    status: null,
    friend: "pending",
  },
  // Not Aiko: a request from a newer account under her exact name.
  "aiko-copy": {
    displayName: "Aiko Tanaka",
    about: "New phone, new account. Add me back!",
    status: null,
    friend: "pending",
  },
  noah: { displayName: "Noah", about: null, status: null, friend: null },
  riku: { displayName: "Riku", about: null, status: null, friend: null },
  hana: { displayName: "Hana", about: null, status: null, friend: null },
  troll: { displayName: "Spam Account", about: null, status: null, friend: null },
  blocked: { displayName: "Blocked", about: null, status: null, friend: "blocked" },
};

export const LOCAL_ACCOUNT_ID = accountId(LOCAL_KEY);
export const LOCAL_DEVICE_ID = deviceId(LOCAL_KEY);
export const LOCAL_ENDPOINT_ID = hexId("endpoint:deniz:desktop");

/**
 * Decision 2026-10-13: the preview a pending request carried -- a thumbnail of the requester's photo,
 * which the backend keeps while the request waits and answers through `profile_avatar`, with no
 * card revision of its own. Sam's request carries one.
 */
const REQUEST_PREVIEW_SPECS = {
  sam: { from: [120, 180, 255], to: [60, 90, 200], skin: [236, 196, 160], cloth: [200, 70, 60] },
};

/**
 * The profile photos the default fixtures hold (test round 1, T9), by account id: the profile
 * revision they came with and the PNG as base64, what `profile_avatar` answers as bytes; a pending
 * request's preview has no revision. The friends without one keep their initials.
 */
export function previewPhotos() {
  const photos = (specs, revision) =>
    Object.entries(specs).map(([key, spec]) => [
      accountId(key),
      { revision, base64: bytesToBase64(photoPng(spec)) },
    ]);
  return Object.fromEntries([...photos(PHOTO_SPECS, 2), ...photos(REQUEST_PREVIEW_SPECS, null)]);
}

/** Who may request in the `requests=N` preview (README): the two default requests, then three more. */
const REQUESTERS = ["sam", "aiko-copy", "noah", "riku", "hana"];

/** `requests=N` in the page's address: exactly N pending friend requests (0 to 5); else the default. */
function requestOverride() {
  const value = new URLSearchParams(globalThis.location?.search ?? "").get("requests");
  const count = value === null ? Number.NaN : Number(value);
  return Number.isInteger(count) && count >= 0 && count <= REQUESTERS.length ? count : null;
}

function friendState(key) {
  const count = requestOverride();
  if (count === null || !REQUESTERS.includes(key)) return PEOPLE[key].friend;
  return REQUESTERS.indexOf(key) < count ? "pending" : null;
}

function contactFor(key) {
  const person = { ...PEOPLE[key], friend: friendState(key) };
  const pending = person.friend === "pending";
  // A pending request shows what its signed request said, and the preview it carried: no card yet.
  const profile =
    person.friend === "blocked"
      ? null
      : {
          displayName: person.displayName,
          about: person.about,
          status: person.status,
          hasAvatar: Object.hasOwn(pending ? REQUEST_PREVIEW_SPECS : PHOTO_SPECS, key),
          photoHash: null,
          banner: person.banner ?? null,
          automated: person.automated === true,
          revision: pending ? null : 2,
        };
  return {
    accountId: accountId(key),
    state: person.friend,
    requestId: pending ? hexId(`request:${key}`).slice(0, 32) : null,
    canAccept: pending,
    canIgnore: pending,
    canBlock: person.friend !== "blocked",
    profile,
  };
}

/** The ready account's contacts: every friend, the pending request, then the blocked account. */
export function previewContacts() {
  return Object.keys(PEOPLE)
    .filter((key) => friendState(key) !== null)
    .map(contactFor);
}

export function previewDevices() {
  return {
    manifestId: hexId("preview-manifest-4"),
    items: [
      {
        deviceId: LOCAL_DEVICE_ID,
        deviceGeneration: 1,
        status: "active",
        isLocal: true,
        unused: false, unseenSinceRestore: false, inactive: false,
        irohEndpointId: LOCAL_ENDPOINT_ID,
        // This device knows its own machine; the desktop reports "now" as its last activity.
        name: "DENIZ-PC",
        platform: "windows",
        addedAtMs: minutesAgo(60 * 24 * 40),
        lastActiveAtMs: minutesAgo(0),
      },
      {
        // A device this machine approved: dated, and nothing else known of it.
        deviceId: hexId("device:deniz:laptop"),
        deviceGeneration: 2,
        status: "active",
        isLocal: false,
        unused: false, unseenSinceRestore: false, inactive: false,
        irohEndpointId: hexId("endpoint:deniz:laptop"),
        name: null,
        platform: null,
        addedAtMs: minutesAgo(60 * 24 * 9),
        lastActiveAtMs: null,
      },
      {
        // A device another device added: nothing is known of it here.
        deviceId: hexId("device:deniz:old-phone"),
        deviceGeneration: 1,
        status: "revoked",
        isLocal: false,
        unused: false, unseenSinceRestore: false, inactive: false,
        irohEndpointId: null,
        name: null,
        platform: null,
        addedAtMs: null,
        lastActiveAtMs: null,
      },
    ],
  };
}

export function previewProfile() {
  const local = PEOPLE[LOCAL_KEY];
  return {
    displayName: local.displayName,
    about: local.about,
    status: local.status,
    hasAvatar: false,
    photoHash: null,
    banner: "generative-05",
    automated: false,
    revision: 3,
  };
}
