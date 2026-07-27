import { describe, expect, it } from "vitest";

import { isFriendInvite, parseOpenIntent } from "./parseOpenIntent";

const accountId = "a".repeat(64);
const friendInvite = "hubfriend2:Abc_123";

describe("validated app-open intents", () => {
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
    ["iroh-hub://files/C%3A%5Csecret", "invalid-path"],
    ["iroh-hub://unknown", "invalid-authority"],
  ])("rejects hostile input %s", (url, error) => {
    expect(parseOpenIntent(url)).toEqual({ ok: false, error });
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
});
