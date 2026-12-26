import { shallow } from "zustand/shallow";
import { describe, expect, it } from "vitest";

import type { ContactSnapshot } from "../../bridge/backend";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import type { ScopedQueryEntry } from "../scopedSpaces/scopedSpaceQueryStore";

import { accountName, contactDisplayName, contactKnownName, knownMemberNames, selectMemberEntries } from "./personName";

const YUKI = "b".repeat(64);
const MERT = "d".repeat(64);

function contact(state: ContactSnapshot["state"], displayName: string | null): ContactSnapshot {
  return {
    accountId: YUKI,
    state,
    requestId: null,
    profile:
      displayName === null ? null : { displayName, about: null, status: null, hasAvatar: false, photoHash: null, banner: null, automated: false, revision: 1 },
    canAccept: false,
    canIgnore: false,
    canBlock: state !== "blocked",
  };
}

function members(names: Record<string, string | null>): ScopedQueryEntry {
  return {
    kind: "members",
    spaceId: "a".repeat(64),
    status: "ready",
    requestGeneration: 1,
    errorCode: null,
    members: Object.entries(names).map(([accountId, displayName]) => ({
      accountId,
      isOwner: false,
      isLocal: false,
      displayName,
      membershipOperationId: "e".repeat(64),
      isAdmin: false,
      roleIds: [],
      hasAvatar: false,
      photoHash: null,
      profileRevision: null,
      automated: false,
    })),
  };
}

describe("the name of an account known by its id", () => {
  const none = new Map<string, string>();

  it("is the friend's own, though no screen has shown their profile yet", () => {
    expect(accountName(YUKI, [contact("accepted", "Yuki")], none, enCatalog)).toBe("Yuki");
    const members = new Map([[YUKI, "Someone else"]]);
    expect(accountName(YUKI, [contact("accepted", "Yuki")], members, enCatalog)).toBe("Yuki");
  });

  it("is a Space member's when they are no contact, then the placeholder", () => {
    expect(accountName(MERT, [], new Map([[MERT, "Mert"]]), enCatalog)).toBe("Mert");
    expect(accountName(MERT, [], none, enCatalog)).toBe("Person DDDD");
  });
});

describe("the name People shows", () => {
  const memberNames = knownMemberNames({ "members:a": members({ [YUKI]: "Yuki Sato", [MERT]: "  " }) });

  it("takes a Space member's own name first for a blocked person", () => {
    expect(contactDisplayName(contact("blocked", "Old name"), memberNames, enCatalog)).toBe("Yuki Sato");
  });

  it("then the contact's cached name, then a placeholder, never the raw id", () => {
    const none = new Map<string, string>();
    expect(contactDisplayName(contact("blocked", "Old name"), none, enCatalog)).toBe("Old name");
    expect(contactDisplayName(contact("blocked", null), none, enCatalog)).toBe("Person BBBB");
    expect(contactDisplayName(contact("blocked", "  "), none, enCatalog)).toBe("Person BBBB");
    expect(contactDisplayName(contact("accepted", null), none, enCatalog)).toBe("Friend BBBB");
    expect(contactDisplayName(contact("accepted", null), none, trCatalog)).toBe("Arkada\u015f BBBB");
  });

  it("keeps a friend's own profile name, the one the reader knows them by", () => {
    expect(contactDisplayName(contact("accepted", "Yuki"), memberNames, enCatalog)).toBe("Yuki");
    expect(contactDisplayName(contact("accepted", null), memberNames, enCatalog)).toBe("Yuki Sato");
  });

  it("collects member and voice names, skipping blank ones", () => {
    const names = knownMemberNames({
      "members:a": members({ [YUKI]: "Yuki Sato", [MERT]: " " }),
      "voice:a": {
        kind: "voiceParticipants",
        spaceId: "a".repeat(64),
        channelId: "c".repeat(64),
        status: "ready",
        requestGeneration: 1,
        errorCode: null,
        participants: [
          { video: false,
            accountId: MERT,
            displayName: "Mert Kaya",
            deviceId: "d1",
            muted: false,
            deafened: false,
            sinceMs: 1,
            isLocal: false,
            link: null,
            blocked: false,
          },
        ],
      },
    });
    expect([...names.entries()]).toEqual([
      [YUKI, "Yuki Sato"],
      [MERT, "Mert Kaya"],
    ]);
  });
});

it("known names share directory precedence without the directory id fallback", () => {
  const memberNames = new Map([[YUKI, " Member "]]);
  expect(contactKnownName(contact("accepted", "Profile"), memberNames)).toBe("Profile");
  expect(contactKnownName(contact("pending", "Profile"), memberNames)).toBe("Member");
  expect(contactKnownName(contact("pending", null), new Map())).toBe("");
});

it("member-entry selection ignores message changes without walking member arrays", () => {
  const entry = members({ [YUKI]: "Yuki" });
  Object.defineProperty(entry, "members", {
    get() { throw new Error("selection must not walk members"); },
  });
  const message: ScopedQueryEntry = {
    kind: "messages", spaceId: "s", channelId: "c", messages: [], nextCursor: null,
    status: "ready", requestGeneration: 1, errorCode: null,
  };
  const before = selectMemberEntries({ member: entry, message });
  const after = selectMemberEntries({ member: entry, message: { ...message } });
  expect(shallow(before, after)).toBe(true);
  expect(shallow(before, selectMemberEntries({ member: members({}) }))).toBe(false);
});


it("reuses the 5,000-member index across message and member-status updates", () => {
  let reads = 0;
  const entry = members({});
  if (entry.kind !== "members") throw new Error("fixture");
  const template = members({ a: "A" });
  if (template.kind !== "members") throw new Error("fixture");
  entry.members = Array.from({ length: 5_000 }, (_, i) => ({
    ...template.members[0]!, accountId: String(i),
    get displayName() { reads++; return `Person ${i}`; },
  }));
  const index = knownMemberNames({ member: entry });
  expect(reads).toBe(5_000);
  for (let i = 0; i < 20; i++) {
    expect(knownMemberNames({ member: { ...entry, requestGeneration: i } })).toBe(index);
  }
  expect(reads).toBe(5_000);
  expect(knownMemberNames({ member: members({ "0": "Renamed" }) }).get("0")).toBe("Renamed");
  expect(knownMemberNames({}).size).toBe(0);
});

it("invalidates on member-list order and removal, preserving first nonblank name", () => {
  const first = members({ a: " First " });
  const second = members({ a: "Second", b: "B" });
  expect(knownMemberNames({ first, second }).get("a")).toBe("First");
  expect(knownMemberNames({ second, first }).get("a")).toBe("Second");
  expect([...knownMemberNames({ first })]).toEqual([["a", "First"]]);
});
