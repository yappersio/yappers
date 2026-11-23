import { describe, expect, it, vi } from "vitest";

import {
  addFriendInvite,
  classifyScopedSpaceLink,
  isFriendInvite,
  parseOpenIntent,
  SPACES_JOIN_OPEN_INTENT_MAX_URL_CHARS,
} from "./parseOpenIntent";

const accountId = "a".repeat(64);
const friendInvite = "hubfriend1:Abc_123";
const shortCode = "4XH2K-9MQ7R";
const lookupCode = "YAPPERS:AAAQEAYEAUDAOCAJBIFQYDIOB4";
const inviteLink = `yapinvite1:${"A".repeat(50)}`;
const joinLink = `yapjoin1:${"B".repeat(50)}`;
// One char past `SCOPED_INVITE_LINK_MAX_CHARS` (8,970, prefix included):
// syntactically well-formed and well under the URL's own raised cap, so
// this exercises the link's own per-kind bound, not the URL length guard.
const oversizedInviteLink = `yapinvite1:${"A".repeat(8_960)}`;
// The longest join link (`SCOPED_JOIN_LINK_MAX_CHARS`, 6,971 chars, prefix
// included -- it carries its link's key, its device's addresses, a signed
// Space name and a bounded extension region) and one char past it.
const longestJoinLink = `yapjoin1:${"B".repeat(6_962)}`;
const oversizedJoinLink = `yapjoin1:${"B".repeat(6_963)}`;

describe("validated app-open intents", () => {
  it("accepts the complete current discovery bound and refuses a longer code", () => {
    const longest = `hubfriend1:${"A".repeat(2814)}`;
    expect(isFriendInvite(longest)).toBe(true);
    expect(isFriendInvite(`${longest}A`)).toBe(false);
    expect(parseOpenIntent(`yappers://people/add?invite=${longest}`)).toEqual({
      ok: true, intent: { kind: "add-friend", invite: longest },
    });
  });
  it("refuses the old scheme and old wrapped link prefixes", () => {
    expect(parseOpenIntent("iroh-hub://devices")).toEqual({ ok: false, error: "invalid-scheme" });
    for (const link of [`hubjoin1:${"B".repeat(50)}`, `hubinvite1:${"A".repeat(50)}`]) {
      expect(classifyScopedSpaceLink(link)).toBeNull();
      expect(parseOpenIntent(`yappers://spaces/join?link=${link}`))
        .toEqual({ ok: false, error: "invalid-query" });
    }
  });

  it("parses a join link when WebView treats the app scheme as an opaque URL", () => {
    const NativeURL = globalThis.URL;
    class OpaqueAppURL extends NativeURL {
      constructor(input: string | URL, base?: string | URL) {
        super(input, base);
        if (String(input).startsWith("yappers://")) {
          Object.defineProperties(this, {
            hostname: { value: "" },
            pathname: { value: String(input).slice("yappers:".length).split(/[?#]/u)[0] },
          });
        }
      }
    }
    vi.stubGlobal("URL", OpaqueAppURL);
    try {
      expect(parseOpenIntent(`yappers://spaces/join?link=${encodeURIComponent(joinLink)}`))
        .toEqual({ ok: true, intent: { kind: "join-space", link: joinLink } });
      expect(parseOpenIntent(`yappers://user@spaces/join?link=${encodeURIComponent(joinLink)}`))
        .toEqual({ ok: false, error: "invalid-authority" });
    } finally { vi.unstubAllGlobals(); }
  });

  it.each([
    [
      "yappers://devices",
      { kind: "navigate", route: { kind: "devices" } },
    ],
    [
      "yappers://activity/",
      { kind: "navigate", route: { kind: "activity" } },
    ],
    [
      `yappers://people/${accountId}`,
      { kind: "open-person", accountId },
    ],
    [
      `yappers://messages/${accountId}`,
      { kind: "open-message", accountId },
    ],
    [
      `yappers://people/add?invite=${friendInvite}`,
      { kind: "add-friend", invite: friendInvite },
    ],
    [
      `yappers://people/add?invite=${shortCode}`,
      { kind: "add-friend", invite: shortCode },
    ],
    [
      `yappers://people/add?invite=${lookupCode}`,
      { kind: "add-friend", invite: lookupCode },
    ],
    [
      "yappers://people/add?invite=AAAQEAYEAUDAOCAJBIFQYDIOB4",
      { kind: "add-friend", invite: lookupCode },
    ],
    [
      `yappers://people/add?invite=${encodeURIComponent("https://yapp.contact/#AAAQEAYEAUDAOCAJBIFQYDIOB4")}`,
      { kind: "add-friend", invite: lookupCode },
    ],
    [
      `yappers://people/add?invite=${encodeURIComponent("https://yapp.contact/#hubfriend1:Abc_123")}`,
      { kind: "add-friend", invite: friendInvite },
    ],
    [
      `yappers://spaces/join?link=${inviteLink}`,
      { kind: "join-space", link: inviteLink },
    ],
    [
      `yappers://spaces/join?link=${joinLink}`,
      { kind: "join-space", link: joinLink },
    ],
    [
      `yappers://spaces/join?link=${encodeURIComponent(`https://yapp.contact/#${inviteLink}`)}`,
      { kind: "join-space", link: inviteLink },
    ],
    [
      `yappers://spaces/join?link=${encodeURIComponent(`https://yapp.contact/#${joinLink}`)}`,
      { kind: "join-space", link: joinLink },
    ],
    // The longest join link still fits the `spaces/join` deep link's cap.
    [
      `yappers://spaces/join?link=${longestJoinLink}`,
      { kind: "join-space", link: longestJoinLink },
    ],
  ])("parses %s into one typed intent", (url, intent) => {
    expect(parseOpenIntent(url)).toEqual({ ok: true, intent });
  });

  it.each([
    ["", "url-too-long"],
    [`yappers://devices/${"a".repeat(4_096)}`, "url-too-long"],
    ["https://people/add", "invalid-scheme"],
    ["YAPPERS://devices", "invalid-scheme"],
    ["yappers://Devices", "invalid-authority"],
    ["yappers://user@devices", "invalid-authority"],
    ["yappers://devices:80", "invalid-authority"],
    ["yappers://devices#fragment", "invalid-authority"],
    ["yappers://people/%ZZ", "invalid-encoding"],
    ["yappers://people/%0A", "invalid-path"],
    ["yappers://people/..", "invalid-path"],
    ["yappers://people/%2e%2e", "invalid-path"],
    [`yappers://people/${accountId}/extra`, "invalid-path"],
    [`yappers://people//${accountId}`, "invalid-path"],
    [`yappers://people/${accountId}/`, "invalid-path"],
    [`yappers://people/${"A".repeat(64)}`, "invalid-id"],
    [`yappers://people/${"g".repeat(64)}`, "invalid-id"],
    [`yappers://people/${"a".repeat(63)}`, "invalid-id"],
    [`yappers://messages/${accountId}?token=secret`, "invalid-query"],
    ["yappers://devices?", "invalid-query"],
    [`yappers://devices?path=C%3A%5Cprivate`, "invalid-query"],
    [
      `yappers://people/add?invite=${friendInvite}&invite=${friendInvite}`,
      "invalid-query",
    ],
    [`yappers://people/add?unknown=${friendInvite}`, "invalid-query"],
    ["yappers://people/add?invite=hub1", "invalid-query"],
    ["yappers://people/add?invite=4XH2K-9MQ7", "invalid-query"],
    ["yappers://people/add?invite=YAPPERS%3Aabc", "invalid-query"],
    [
      `yappers://people/add?invite=${encodeURIComponent("https://yappers.io/#AAAQEAYEAUDAOCAJBIFQYDIOB4")}`,
      "invalid-query",
    ],
    [`yappers://people/add?invite=${friendInvite}%00`, "invalid-query"],
    [`yappers://people/%2F${accountId}`, "invalid-path"],
    [`yappers://people/${accountId}%2F`, "invalid-path"],
    [`yappers://people/${accountId}%2Fextra`, "invalid-path"],
    [`yappers://messages/${accountId}%2F`, "invalid-path"],
    ["yappers://people/add%2F", "invalid-path"],
    ["yappers://spaces/space-a", "unsupported-destination"],
    ["yappers://spaces", "unsupported-destination"],
    ["yappers://spaces/", "unsupported-destination"],
    ["yappers://files/C%3A%5Csecret", "invalid-path"],
    ["yappers://unknown", "invalid-authority"],
    // `spaces/join`'s `link` query value, its own length bound, its own
    // charset, and the query key it must arrive under -- every other route
    // (above) is asserted unchanged by this same table.
    ["yappers://spaces/join", "invalid-query"],
    [`yappers://spaces/join?invite=${inviteLink}`, "invalid-query"],
    [`yappers://spaces/join?link=${joinLink}&link=${joinLink}`, "invalid-query"],
    [`yappers://spaces/join?link=${inviteLink}&extra=1`, "invalid-query"],
    [`yappers://spaces/join?link=${oversizedInviteLink}`, "invalid-query"],
    [`yappers://spaces/join?link=${encodeURIComponent(`https://yappers.io/#${joinLink}`)}`, "invalid-query"],
    [`yappers://spaces/join?link=yapinvite2:${"A".repeat(20)}`, "invalid-query"],
    [`yappers://spaces/join?link=yapinvite1:not-base64!`, "invalid-query"],
    // "/" is in base64's standard alphabet but not base64url's -- rejected
    // the same way `assertPrefixedLinkText` (`scopedValidation.ts`) rejects
    // it for the bridge's own redeem calls.
    [`yappers://spaces/join?link=yapinvite1:AAA/BBB`, "invalid-query"],
    [`yappers://spaces/join?link=${inviteLink}%00`, "invalid-query"],
    [
      `yappers://spaces/join?link=yapinvite1:${"A".repeat(
        SPACES_JOIN_OPEN_INTENT_MAX_URL_CHARS,
      )}`,
      "url-too-long",
    ],
  ])("rejects hostile input %s", (url, error) => {
    expect(parseOpenIntent(url)).toEqual({ ok: false, error });
  });

  it("keeps every other route's own length bound unchanged by the wider spaces/join cap", () => {
    // Well past the general 4,096-char guard, but nowhere near
    // `SPACES_JOIN_OPEN_INTENT_MAX_URL_CHARS` -- still rejected, because
    // only a URL starting with `spaces/join`'s own literal prefix gets the
    // wider cap.
    const url = `yappers://messages/${accountId}?token=${"a".repeat(5_000)}`;
    expect(parseOpenIntent(url)).toEqual({ ok: false, error: "url-too-long" });
  });

  it("does not loosen files/audio/streams now that spaces has its own branch", () => {
    for (const host of ["files", "audio", "streams"]) {
      expect(parseOpenIntent(`yappers://${host}/plain`)).toEqual({
        ok: false,
        error: "unsupported-destination",
      });
    }
  });

  it("never returns the raw URL or forbidden secret fields", () => {
    const parsed = parseOpenIntent(
      `yappers://people/add?invite=${friendInvite}`,
    );
    expect(parsed.ok).toBe(true);
    expect(Object.keys(parsed.ok ? parsed.intent : {})).not.toContain("url");
    expect(JSON.stringify(parsed)).not.toContain("seed");
    expect(JSON.stringify(parsed)).not.toContain("messageBody");
    expect(JSON.stringify(parsed)).not.toContain("filesystemPath");
  });

  it("shares the strict friend-code recognizer with local proposals", () => {
    expect(isFriendInvite(friendInvite)).toBe(true);
    expect(isFriendInvite("HUBFRIEND2:Abc_123")).toBe(false);
    expect(isFriendInvite("hub1-secret")).toBe(false);
  });

  it("hands Add person a short or lookup code in its canonical form, or a long invite as it stands", () => {
    expect(addFriendInvite(" 4xh2k 9mq7r ")).toBe(shortCode);
    expect(addFriendInvite(" yappers:aaaqeayeaudaocajbifqydiob4 ")).toBe(lookupCode);
    expect(addFriendInvite("https://yapp.contact/#AAAQEAYEAUDAOCAJBIFQYDIOB4")).toBe(lookupCode);
    expect(addFriendInvite("https://yapp.contact/#4xh2k-9mq7r")).toBe(shortCode);
    expect(addFriendInvite("https://yapp.contact/#hubfriend1:Abc_123")).toBe(friendInvite);
    expect(addFriendInvite("hub1")).toBeNull();
  });

  // `classifyScopedSpaceLink` is the one shared validator this route and
  // the DM timeline's invitation-card detector both use
  // (`messagePresentation.ts`'s own `detectSpaceInviteLinkMessage`).
  it("classifies a raw invite or join link by prefix, charset and its own per-kind length bound", () => {
    expect(classifyScopedSpaceLink(inviteLink)).toBe("invite");
    expect(classifyScopedSpaceLink(joinLink)).toBe("join");
    expect(classifyScopedSpaceLink(oversizedInviteLink)).toBeNull();
    expect(classifyScopedSpaceLink(longestJoinLink)).toBe("join");
    expect(classifyScopedSpaceLink(oversizedJoinLink)).toBeNull();
    expect(classifyScopedSpaceLink("yapinvite2:Abc_123")).toBeNull();
    expect(classifyScopedSpaceLink("YAPINVITE1:Abc_123")).toBeNull();
    expect(classifyScopedSpaceLink("yapinvite1:not-base64!")).toBeNull();
    expect(classifyScopedSpaceLink("yapinvite1:")).toBeNull();
    expect(classifyScopedSpaceLink("")).toBeNull();
  });
});
