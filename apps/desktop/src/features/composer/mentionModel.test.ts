import { describe, expect, it } from "vitest";

import { mentionsName } from "../../app/notifications/mentions";
import type { ScopedSpacePresence } from "../../bridge/scopedPresenceBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { scopedMemberNames, type ScopedAuthorNaming } from "../scopedSpaces/scopedTimelineAdapter";

import {
  MENTION_LIST_MAX,
  MENTION_QUERY_MAX,
  applyMention,
  findMentionToken,
  mentionCandidates,
  mentionMatches,
  type MentionCandidate,
} from "./mentionModel";

const SELF = "a".repeat(64);

function candidate(name: string, online: boolean | null = null, accountId = name): MentionCandidate {
  return { accountId, name, online };
}

describe("the mention being typed", () => {
  it("opens at an @ that starts the text, follows a space or a line break, or follows an opening mark", () => {
    expect(findMentionToken("@", 1)).toEqual({ start: 0, end: 1, query: "" });
    expect(findMentionToken("hey @ca", 7)).toEqual({ start: 4, end: 7, query: "ca" });
    expect(findMentionToken("line one\n@ca", 12)).toEqual({ start: 9, end: 12, query: "ca" });
    expect(findMentionToken("(@ca", 4)).toEqual({ start: 1, end: 4, query: "ca" });
    expect(findMentionToken("@@ca", 4)).toEqual({ start: 1, end: 4, query: "ca" });
  });

  it("is no mention inside an address or a word", () => {
    expect(findMentionToken("mail me@caner.test", 17)).toBeNull();
    expect(findMentionToken("mail me@ca", 10)).toBeNull();
    expect(findMentionToken("x_@ca", 5)).toBeNull();
    expect(findMentionToken("hello @ca", 5)).toBeNull();
    expect(findMentionToken("nothing here", 12)).toBeNull();
    expect(findMentionToken("", 0)).toBeNull();
  });

  it("goes on across a space in a name, but not across a line break or past a space right after the @", () => {
    expect(findMentionToken("@Caner Yil", 10)).toEqual({ start: 0, end: 10, query: "Caner Yil" });
    expect(findMentionToken("@ hello", 7)).toBeNull();
    expect(findMentionToken("@Caner\nhello", 12)).toBeNull();
  });

  it("stops looking past the longest query", () => {
    const long = `@${"x".repeat(MENTION_QUERY_MAX)}`;
    expect(findMentionToken(long, long.length)?.query).toHaveLength(MENTION_QUERY_MAX);
    const tooLong = `${long}x`;
    expect(findMentionToken(tooLong, tooLong.length)).toBeNull();
  });

  it("looks up to the caret, and takes the rest of the word the caret stands in", () => {
    expect(findMentionToken("hey @Caner, look", 7)).toEqual({ start: 4, end: 10, query: "Ca" });
    expect(findMentionToken("hey @Caner, look", 10)).toEqual({ start: 4, end: 10, query: "Caner" });
    // A caret before the @ is outside the mention.
    expect(findMentionToken("hey @Caner", 3)).toBeNull();
  });

  it("agrees with mention detection on what a mention is", () => {
    for (const text of ["hey @Caner", "mail me@caner.test", "(@Caner)", "x_@Caner", "a.@Caner"]) {
      const token = findMentionToken(text, text.length);
      expect(token !== null, text).toBe(mentionsName(text, "Caner"));
    }
  });
});

describe("who a query points at", () => {
  const people = [
    candidate("Zeynep", false),
    candidate("Caner Yilmaz", false),
    candidate("Aiko", true),
    candidate("Canan", true),
    candidate("Mert Caner", null),
    candidate("Deniz", null),
  ];

  it("lists everyone for a bare @, online ones first and then by name", () => {
    expect(mentionMatches(people, "").map((person) => person.name)).toEqual([
      "Aiko",
      "Canan",
      "Caner Yilmaz",
      "Deniz",
      "Mert Caner",
      "Zeynep",
    ]);
  });

  it("puts a name that begins with the letters before one with a later word that does", () => {
    expect(mentionMatches(people, "can").map((person) => person.name)).toEqual([
      "Canan",
      "Caner Yilmaz",
      "Mert Caner",
    ]);
    expect(mentionMatches(people, "caner").map((person) => person.name)).toEqual(["Caner Yilmaz", "Mert Caner"]);
  });

  it("keeps only the best few, in the order a whole sort gives", () => {
    const many = Array.from({ length: 40 }, (_, index) =>
      candidate(`Can ${String.fromCharCode(122 - (index % 26))}${index}`, index % 3 === 0 ? true : null));
    const names = mentionMatches(many, "can", 5).map((person) => person.name);
    const whole = mentionMatches(many, "can", many.length).map((person) => person.name);
    expect(whole).toHaveLength(many.length);
    expect(names).toEqual(whole.slice(0, 5));
    expect(mentionMatches(many, "can", 0)).toEqual([]);
  });

  it("matches across a space, ignoring case", () => {
    expect(mentionMatches(people, "Caner Y").map((person) => person.name)).toEqual(["Caner Yilmaz"]);
    expect(mentionMatches(people, "MERT c").map((person) => person.name)).toEqual(["Mert Caner"]);
    expect(mentionMatches(people, "nobody")).toEqual([]);
  });

  it("folds accents and the Turkish dotless i as mention detection does", () => {
    const turkish = [candidate("\u00c7a\u011fr\u0131"), candidate("\u0130rem"), candidate("Caf\u00e9")];
    expect(mentionMatches(turkish, "cagri").map((person) => person.name)).toEqual(["\u00c7a\u011fr\u0131"]);
    expect(mentionMatches(turkish, "irem").map((person) => person.name)).toEqual(["\u0130rem"]);
    expect(mentionMatches(turkish, "\u0130R").map((person) => person.name)).toEqual(["\u0130rem"]);
    expect(mentionMatches(turkish, "cafe").map((person) => person.name)).toEqual(["Caf\u00e9"]);
    // The name a suggestion writes is found again by mention detection, whatever was typed.
    expect(mentionsName("hi @\u00c7a\u011fr\u0131", "\u00c7a\u011fr\u0131")).toBe(true);
  });

  it("shows at most eight, and never a person with no name", () => {
    const crowd = Array.from({ length: 30 }, (_, index) => candidate(`Person ${String(index).padStart(2, "0")}`));
    expect(mentionMatches(crowd, "")).toHaveLength(MENTION_LIST_MAX);
    expect(mentionMatches(crowd, "person 2", 3)).toHaveLength(3);
    expect(mentionMatches([candidate("  ")], "")).toEqual([]);
  });

  it("orders two people of one name by account id, so the list never flickers", () => {
    const twins = [candidate("Alex", null, "z"), candidate("Alex", null, "a")];
    expect(mentionMatches(twins, "al").map((person) => person.accountId)).toEqual(["a", "z"]);
  });
});

describe("picking a name", () => {
  const aiko = candidate("Aiko Tanaka", true);

  it("writes the @ and the name and a space, and puts the caret after it", () => {
    const value = "hey @ai and the rest";
    const token = findMentionToken(value, 7);
    if (token === null) throw new Error("expected a token");
    const result = applyMention(value, token, aiko);
    expect(result.value).toBe("hey @Aiko Tanaka  and the rest".replace("  ", " "));
    expect(result.caret).toBe("hey @Aiko Tanaka ".length);
  });

  it("does not write a second space where one follows already", () => {
    const value = "@ai rest";
    const token = findMentionToken(value, 3);
    if (token === null) throw new Error("expected a token");
    expect(applyMention(value, token, aiko)).toEqual({ value: "@Aiko Tanaka rest", caret: "@Aiko Tanaka ".length });
  });

  it("takes the whole word the caret stands in", () => {
    const value = "hey @aiko!";
    const token = findMentionToken(value, 7);
    if (token === null) throw new Error("expected a token");
    expect(applyMention(value, token, aiko).value).toBe("hey @Aiko Tanaka !");
  });

  it("writes a mention that mention detection finds", () => {
    const token = findMentionToken("@ai", 3);
    if (token === null) throw new Error("expected a token");
    const { value } = applyMention("@ai", token, aiko);
    expect(mentionsName(value, "Aiko Tanaka")).toBe(true);
  });
});

describe("who a Space's message can mention", () => {
  function member(accountId: string, displayName: string | null, isLocal = false): ScopedSpaceMember {
    return {
      accountId,
      isOwner: false,
      isLocal,
      displayName,
      membershipOperationId: "m".repeat(64),
      isAdmin: false,
      roleIds: [],
      hasAvatar: false,
      photoHash: null,
      profileRevision: null,
      automated: false,
    };
  }

  const AIKO = "b".repeat(64);
  const KENJI = "c".repeat(64);
  const NAMELESS = "d".repeat(64);
  const members = [
    member(SELF, "Deniz", true),
    member(AIKO, "Aiko"),
    member(KENJI, "Kenji"),
    member(NAMELESS, null),
  ];
  const naming: ScopedAuthorNaming = {
    localAccountId: SELF,
    localName: "Deniz",
    youLabel: "You",
    contacts: [],
    memberNames: scopedMemberNames(members),
  };
  const presence: ScopedSpacePresence = {
    sharing: true,
    members: [
      { accountId: AIKO, online: true, lastSeenMs: null, link: null },
      { accountId: KENJI, online: false, lastSeenMs: 5, link: null },
    ],
  };

  it("is everyone but the reader and those with no name, online as presence says", () => {
    expect(mentionCandidates(members, naming, presence)).toEqual([
      { accountId: AIKO, name: "Aiko", online: true, bot: false },
      { accountId: KENJI, name: "Kenji", online: false, bot: false },
    ]);
  });

  it("knows nobody's presence before it has answered", () => {
    expect(mentionCandidates(members, naming, null).map((person) => person.online)).toEqual([null, null]);
  });

  it("names a member as the timeline does, a friend by the name the reader knows them by", () => {
    const friendly: ScopedAuthorNaming = {
      ...naming,
      contacts: [
        {
          accountId: AIKO,
          state: "accepted",
          profile: { displayName: "Aiko-chan", about: "", status: null, hasAvatar: false, photoHash: null, revision: 1 },
        } as never,
      ],
    };
    expect(mentionCandidates(members, friendly, presence)[0]?.name).toBe("Aiko-chan");
  });

  it("is nobody before the members are loaded", () => {
    expect(mentionCandidates(null, naming, presence)).toEqual([]);
  });

  it("lists a member once", () => {
    expect(mentionCandidates([...members, member(AIKO, "Aiko")], naming, presence)).toHaveLength(2);
  });
});
