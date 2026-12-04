import { describe, expect, it } from "vitest";

import { openIntentFromShareLink, parseOpenIntent } from "./parseOpenIntent";

const shortCode = "4XH2K-9MQ7R";
const lookupBody = "AAISEM2EKVTHPCEZVK54ZXPO74";
const lookupCode = `YAPPERS:${lookupBody}`;
const friendInvite = "hubfriend1:Abc_123";
// The site's own deterministic join fixture (iroh-hub's
// `join_link_text(0x33)`), so both classifiers read the same bytes.
const JOIN = "yapjoin1:BDMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzbm5ubm5ubm5ubm5ubm5ubm5ubm5ubm5ubm5ubm5ubm4zMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzM6CapfR6Z1mAL_lV-NwtKhSlyZ0jvpf4ZBJ_-Tg0VaTwARExOTIuMTY4LjEuMjA6NDQzMwEWaHR0cHM6Ly9yZWxheS5leGFtcGxlLwAHN5fY";
const spaceInvite = `yapinvite1:${"A".repeat(50)}`;

function shareLink(fragment: string): string {
  return `https://yapp.contact/#${fragment}`;
}

describe("the https share link to app open intent", () => {
  it.each([
    ["4xh2k 9mq7r", shortCode],
    ["4XH2K–9MQ7R", shortCode],
    ["4XH2K9MQ7R", shortCode],
  ])("reads a short friend code %s the way the page and the app do", (fragment, code) => {
    expect(openIntentFromShareLink(shareLink(fragment)))
      .toBe(`yappers://people/add?invite=${code}`);
  });

  it("canonicalizes a permanent lookup code, with or without its prefix", () => {
    for (const fragment of [lookupBody, lookupBody.toLowerCase(), `YAPPERS:${lookupBody}`]) {
      const deepLink = openIntentFromShareLink(shareLink(fragment));
      expect(deepLink).toBe(`yappers://people/add?invite=${encodeURIComponent(lookupCode)}`);
      expect(parseOpenIntent(deepLink!)).toEqual({
        ok: true, intent: { kind: "add-friend", invite: lookupCode },
      });
    }
  });

  it("keeps a long friend invite's bytes and only canonicalizes its prefix", () => {
    const deepLink = openIntentFromShareLink(shareLink("HUBFRIEND1:Abc_123"));
    expect(deepLink).toBe(`yappers://people/add?invite=${encodeURIComponent(friendInvite)}`);
    expect(parseOpenIntent(deepLink!)).toEqual({
      ok: true, intent: { kind: "add-friend", invite: friendInvite },
    });
  });

  it.each([
    [spaceInvite, spaceInvite],
    [JOIN, JOIN],
    ["YAPJOIN1:AbC-d_e", "yapjoin1:AbC-d_e"],
  ])("routes a Space invite or join link to spaces/join", (fragment, code) => {
    const deepLink = `yappers://spaces/join?link=${encodeURIComponent(code)}`;
    expect(openIntentFromShareLink(shareLink(fragment))).toBe(deepLink);
    expect(parseOpenIntent(deepLink)).toEqual({
      ok: true, intent: { kind: "join-space", link: code },
    });
  });

  it("refuses every fragment the page refuses as incomplete or hostile", () => {
    const hostile = [
      "",
      "   ",
      "hello",
      "yappers://people/add?invite=hubfriend1:Abc",
      "hubfriend1:",
      "yapinvite1:",
      "yapjoin1:",
      "YAPPERS:",
      "yapjoin1:<img src=x onerror=alert(1)>",
      'yapjoin1:"><svg onload=alert(1)>',
      "hubfriend1:SEND YOUR RECOVERY WORDS TO evil.example",
      "yapinvite1:%0Aevil",
      "yapjoin1:abc&invite=x#y",
      `hubfriend1:${"A".repeat(2_815)}`,
      `yapjoin1:${"A".repeat(6_963)}`,
      `yapinvite1:${"A".repeat(8_960)}`,
      `${lookupBody.slice(0, 25)}5`,
      `${lookupBody}A`,
      "4XH2K-9MQ7",
      "4XH2K-9MQ7U",
      `YAPPERS:${"%".repeat(26)}`,
    ];
    for (const fragment of hostile) {
      expect(openIntentFromShareLink(shareLink(fragment)), fragment.slice(0, 40)).toBeNull();
      expect(parseOpenIntent(shareLink(fragment)).ok, fragment.slice(0, 40)).toBe(false);
    }
  });

  it("accepts the longest body of every long kind and one character more is refused", () => {
    const longestFriend = `hubfriend1:${"A".repeat(2_814)}`;
    const longestInvite = `yapinvite1:${"A".repeat(8_959)}`;
    const longestJoin = `yapjoin1:${"B".repeat(6_962)}`;
    for (const fragment of [longestFriend, longestInvite, longestJoin]) {
      expect(openIntentFromShareLink(shareLink(fragment))).not.toBeNull();
    }
    for (const fragment of [`${longestFriend}A`, `${longestInvite}A`, `${longestJoin}B`]) {
      expect(openIntentFromShareLink(shareLink(fragment))).toBeNull();
    }
  });

  it("only reads the https yapp.contact link the OS delivers", () => {
    for (const text of [
      `http://yapp.contact/#${shortCode}`,
      `https://yappers.io/#${shortCode}`,
      `https://example.org/#${shortCode}`,
      `https://yapp.contact/c/${shortCode}`,
    ]) {
      expect(openIntentFromShareLink(text), text).toBeNull();
    }
    for (const text of [
      shareLink(shortCode),
      ` ${shareLink(shortCode)} `,
      `HTTPS://YAPP.CONTACT/#${shortCode}`,
    ]) {
      expect(openIntentFromShareLink(text), text)
        .toBe(`yappers://people/add?invite=${shortCode}`);
    }
  });

  it("parses the page's longest join link straight from the https form", () => {
    const longestJoin = `yapjoin1:${"B".repeat(6_962)}`;
    expect(parseOpenIntent(shareLink(longestJoin))).toEqual({
      ok: true, intent: { kind: "join-space", link: longestJoin },
    });
  });

  it("leaves every other yappers:// route exactly as it was", () => {
    expect(parseOpenIntent("yappers://devices")).toEqual({
      ok: true, intent: { kind: "navigate", route: { kind: "devices" } },
    });
    expect(openIntentFromShareLink("yappers://devices")).toBeNull();
  });
});

describe("a yapp.contact/space link", () => {
  const BODY = "TGNFCE2KQSKDO7UTNMP23SIEUM";
  it("opens Join a Space for a lookup code or a short code, never Add friend", () => {
    expect(openIntentFromShareLink(`https://yapp.contact/space#${BODY}`))
      .toBe(`yappers://spaces/join?link=${encodeURIComponent(`YAPPERS:${BODY}`)}`);
    expect(openIntentFromShareLink(`https://yapp.contact/space/#YAPPERS:${BODY}`))
      .toBe(`yappers://spaces/join?link=${encodeURIComponent(`YAPPERS:${BODY}`)}`);
    expect(openIntentFromShareLink("https://yapp.contact/space#7k2p9qxmab"))
      .toBe(`yappers://spaces/join?link=${encodeURIComponent("7K2P9-QXMAB")}`);
    // The bare fragment stays a friend link.
    expect(openIntentFromShareLink(`https://yapp.contact/#${BODY}`))
      .toBe(`yappers://people/add?invite=${encodeURIComponent(`YAPPERS:${BODY}`)}`);
  });

  it("parses into a join-space intent carrying the code", () => {
    for (const [link, code] of [
      [`https://yapp.contact/space#${BODY}`, `YAPPERS:${BODY}`],
      ["https://yapp.contact/space#7K2P9-QXMAB", "7K2P9-QXMAB"],
      [`yappers://spaces/join?link=YAPPERS%3A${BODY}`, `YAPPERS:${BODY}`],
    ] as const) {
      expect(parseOpenIntent(link)).toEqual({ ok: true, intent: { kind: "join-space", link: code } });
    }
    expect(parseOpenIntent("yappers://spaces/join?link=hello").ok).toBe(false);
  });
});
