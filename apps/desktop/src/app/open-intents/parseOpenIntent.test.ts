import { describe, expect, it, vi } from "vitest";

import {
  classifyScopedSpaceLink,
  isFriendInvite,
  parseOpenIntent,
  SPACES_JOIN_OPEN_INTENT_MAX_URL_CHARS,
} from "./parseOpenIntent";

const accountId = "a".repeat(64);
const friendInvite = "hubfriend2:Abc_123";
const inviteLink = `hubinvite1:${"A".repeat(50)}`;
const joinLink = `hubjoin1:${"B".repeat(50)}`;
// One char past `SCOPED_INVITE_LINK_MAX_CHARS` (8,192, prefix included):
// syntactically well-formed and well under the URL's own raised cap, so
// this exercises the link's own per-kind bound, not the URL length guard.
const oversizedInviteLink = `hubinvite1:${"A".repeat(8_182)}`;
// The longest join link (`SCOPED_JOIN_LINK_MAX_CHARS`, 5,941 chars, prefix
// included -- it carries its link's key, its device's addresses and a signed
// Space name) and one char past it.
const longestJoinLink = `hubjoin1:${"B".repeat(5_932)}`;
const oversizedJoinLink = `hubjoin1:${"B".repeat(5_933)}`;

describe("validated app-open intents", () => {
  it("parses a join link when WebView treats the app scheme as an opaque URL", () => {
    const NativeURL = globalThis.URL;
    class OpaqueAppURL extends NativeURL {
      constructor(input: string | URL, base?: string | URL) {
        super(input, base);
        if (String(input).startsWith("iroh-hub://")) {
          Object.defineProperties(this, {
            hostname: { value: "" },
            pathname: { value: String(input).slice("iroh-hub:".length).split(/[?#]/u)[0] },
          });
        }
      }
    }
    vi.stubGlobal("URL", OpaqueAppURL);
    try {
      expect(parseOpenIntent(`iroh-hub://spaces/join?link=${encodeURIComponent(joinLink)}`))
        .toEqual({ ok: true, intent: { kind: "join-space", link: joinLink } });
      expect(parseOpenIntent(`iroh-hub://user@spaces/join?link=${encodeURIComponent(joinLink)}`))
        .toEqual({ ok: false, error: "invalid-authority" });
    } finally { vi.unstubAllGlobals(); }
  });

  it.each([
    [
      "iroh-hub://devices",
      { kind: "navigate", route: { kind: "devices" } },
    ],
    [
      "iroh-hub://activity/",
      { kind: "navigate", route: { kind: "activity" } },
    ],
    [
      `iroh-hub://people/${accountId}`,
      { kind: "open-person", accountId },
    ],
    [
      `iroh-hub://messages/${accountId}`,
      { kind: "open-message", accountId },
    ],
    [
      `iroh-hub://people/add?invite=${friendInvite}`,
      { kind: "add-friend", invite: friendInvite },
    ],
    [
      `iroh-hub://spaces/join?link=${inviteLink}`,
      { kind: "join-space", link: inviteLink },
    ],
    [
      `iroh-hub://spaces/join?link=${joinLink}`,
      { kind: "join-space", link: joinLink },
    ],
    // The longest join link still fits the `spaces/join` deep link's cap.
    [
      `iroh-hub://spaces/join?link=${longestJoinLink}`,
      { kind: "join-space", link: longestJoinLink },
    ],
  ])("parses %s into one typed intent", (url, intent) => {
    expect(parseOpenIntent(url)).toEqual({ ok: true, intent });
  });

  it.each([
    ["", "url-too-long"],
    [`iroh-hub://devices/${"a".repeat(4_096)}`, "url-too-long"],
    ["https://people/add", "invalid-scheme"],
    ["IROH-HUB://devices", "invalid-scheme"],
    ["iroh-hub://Devices", "invalid-authority"],
    ["iroh-hub://user@devices", "invalid-authority"],
    ["iroh-hub://devices:80", "invalid-authority"],
    ["iroh-hub://devices#fragment", "invalid-authority"],
    ["iroh-hub://people/%ZZ", "invalid-encoding"],
    ["iroh-hub://people/%0A", "invalid-path"],
    ["iroh-hub://people/..", "invalid-path"],
    ["iroh-hub://people/%2e%2e", "invalid-path"],
    [`iroh-hub://people/${accountId}/extra`, "invalid-path"],
    [`iroh-hub://people//${accountId}`, "invalid-path"],
    [`iroh-hub://people/${accountId}/`, "invalid-path"],
    [`iroh-hub://people/${"A".repeat(64)}`, "invalid-id"],
    [`iroh-hub://people/${"g".repeat(64)}`, "invalid-id"],
    [`iroh-hub://people/${"a".repeat(63)}`, "invalid-id"],
    [`iroh-hub://messages/${accountId}?token=secret`, "invalid-query"],
    ["iroh-hub://devices?", "invalid-query"],
    [`iroh-hub://devices?path=C%3A%5Cprivate`, "invalid-query"],
    [
      `iroh-hub://people/add?invite=${friendInvite}&invite=${friendInvite}`,
      "invalid-query",
    ],
    [`iroh-hub://people/add?unknown=${friendInvite}`, "invalid-query"],
    ["iroh-hub://people/add?invite=hub1-secret", "invalid-query"],
    [`iroh-hub://people/add?invite=${friendInvite}%00`, "invalid-query"],
    [`iroh-hub://people/%2F${accountId}`, "invalid-path"],
    [`iroh-hub://people/${accountId}%2F`, "invalid-path"],
    [`iroh-hub://people/${accountId}%2Fextra`, "invalid-path"],
    [`iroh-hub://messages/${accountId}%2F`, "invalid-path"],
    ["iroh-hub://people/add%2F", "invalid-path"],
    ["iroh-hub://canvases/canvas-a", "unsupported-destination"],
    ["iroh-hub://spaces/space-a", "unsupported-destination"],
    ["iroh-hub://spaces", "unsupported-destination"],
    ["iroh-hub://spaces/", "unsupported-destination"],
    ["iroh-hub://files/C%3A%5Csecret", "invalid-path"],
    ["iroh-hub://unknown", "invalid-authority"],
    // `spaces/join`'s `link` query value, its own length bound, its own
    // charset, and the query key it must arrive under -- every other route
    // (above) is asserted unchanged by this same table.
    ["iroh-hub://spaces/join", "invalid-query"],
    [`iroh-hub://spaces/join?invite=${inviteLink}`, "invalid-query"],
    [`iroh-hub://spaces/join?link=${joinLink}&link=${joinLink}`, "invalid-query"],
    [`iroh-hub://spaces/join?link=${inviteLink}&extra=1`, "invalid-query"],
    [`iroh-hub://spaces/join?link=${oversizedInviteLink}`, "invalid-query"],
    [`iroh-hub://spaces/join?link=hubinvite2:${"A".repeat(20)}`, "invalid-query"],
    [`iroh-hub://spaces/join?link=hubinvite1:not-base64!`, "invalid-query"],
    // "/" is in base64's standard alphabet but not base64url's -- rejected
    // the same way `assertPrefixedLinkText` (`scopedValidation.ts`) rejects
    // it for the bridge's own redeem calls.
    [`iroh-hub://spaces/join?link=hubinvite1:AAA/BBB`, "invalid-query"],
    [`iroh-hub://spaces/join?link=${inviteLink}%00`, "invalid-query"],
    [
      `iroh-hub://spaces/join?link=hubinvite1:${"A".repeat(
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
    const url = `iroh-hub://messages/${accountId}?token=${"a".repeat(5_000)}`;
    expect(parseOpenIntent(url)).toEqual({ ok: false, error: "url-too-long" });
  });

  it("does not loosen files/audio/streams now that spaces has its own branch", () => {
    for (const host of ["files", "audio", "streams"]) {
      expect(parseOpenIntent(`iroh-hub://${host}/plain`)).toEqual({
        ok: false,
        error: "unsupported-destination",
      });
    }
  });

  it("never returns the raw URL or forbidden secret fields", () => {
    const parsed = parseOpenIntent(
      `iroh-hub://people/add?invite=${friendInvite}`,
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

  // `classifyScopedSpaceLink` is the one shared validator this route and
  // the DM timeline's invitation-card detector both use
  // (`messagePresentation.ts`'s own `detectSpaceInviteLinkMessage`).
  it("classifies a raw invite or join link by prefix, charset and its own per-kind length bound", () => {
    expect(classifyScopedSpaceLink(inviteLink)).toBe("invite");
    expect(classifyScopedSpaceLink(joinLink)).toBe("join");
    expect(classifyScopedSpaceLink(oversizedInviteLink)).toBeNull();
    expect(classifyScopedSpaceLink(longestJoinLink)).toBe("join");
    expect(classifyScopedSpaceLink(oversizedJoinLink)).toBeNull();
    expect(classifyScopedSpaceLink("hubinvite2:Abc_123")).toBeNull();
    expect(classifyScopedSpaceLink("HUBINVITE1:Abc_123")).toBeNull();
    expect(classifyScopedSpaceLink("hubinvite1:not-base64!")).toBeNull();
    expect(classifyScopedSpaceLink("hubinvite1:")).toBeNull();
    expect(classifyScopedSpaceLink("")).toBeNull();
  });
});
