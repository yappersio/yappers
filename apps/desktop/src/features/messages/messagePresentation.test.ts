import { describe, expect, it } from "vitest";

import {
  detectSpaceInviteLinkMessage,
  isEmojiOnlyMessage,
} from "./messagePresentation";

describe("message presentation", () => {
  it("recognizes pictographic-only content without treating normal text as emoji", () => {
    expect(isEmojiOnlyMessage("🫶🏽 🌊")).toBe(true);
    expect(isEmojiOnlyMessage("hello 🫶🏽")).toBe(false);
    expect(isEmojiOnlyMessage("")).toBe(false);
  });
  it("recognizes complete keycaps, tag flags and Unicode 17 while leaving text presentation alone", () => {
    for (const text of ["0\ufe0f\u20e3", "#\ufe0f\u20e3", "*\ufe0f\u20e3",
      "\u{1F3F4}\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}", "\u{1FAEA}"]) {
      expect(isEmojiOnlyMessage(text), text).toBe(true);
    }
    expect(isEmojiOnlyMessage("\u00a9")).toBe(false);
    expect(isEmojiOnlyMessage("\u2764\ufe0e")).toBe(false);
    expect(isEmojiOnlyMessage("1")).toBe(false);
  });
});

describe("Space-invitation message detection (MVP plan section 2.4)", () => {
  const inviteLink = `yapinvite1:${"A".repeat(20)}`;
  const joinLink = `yapjoin1:${"B".repeat(20)}`;

  it("recognizes a raw invite link as the exact, trimmed message body", () => {
    expect(detectSpaceInviteLinkMessage(inviteLink)).toEqual({
      kind: "invite",
      link: inviteLink,
    });
  });

  it("recognizes a raw join link, trimming surrounding whitespace only", () => {
    expect(detectSpaceInviteLinkMessage(`  ${joinLink}\n`)).toEqual({
      kind: "join",
      link: joinLink,
    });
  });

  it("recognizes the yappers://spaces/join deep-link form and extracts its wrapped link", () => {
    expect(
      detectSpaceInviteLinkMessage(
        `yappers://spaces/join?link=${inviteLink}`,
      ),
    ).toEqual({ kind: "invite", link: inviteLink });
    expect(
      detectSpaceInviteLinkMessage(`yappers://spaces/join?link=${joinLink}`),
    ).toEqual({ kind: "join", link: joinLink });
  });

  it("recognizes the yapp.contact link and strips it to the raw code", () => {
    expect(detectSpaceInviteLinkMessage(`https://yapp.contact/#${inviteLink}`)).toEqual({
      kind: "invite",
      link: inviteLink,
    });
    expect(detectSpaceInviteLinkMessage(`yapp.contact/#${joinLink}`)).toEqual({
      kind: "join",
      link: joinLink,
    });
    expect(detectSpaceInviteLinkMessage("https://yapp.contact/#4XH2K-9MQ7R")).toBeNull();
    expect(detectSpaceInviteLinkMessage("https://yappers.io/#yapjoin1:Abc_123")).toBeNull();
  });

  it("recognizes a Space code's yapp.contact/space link, with or without the dash or scheme", () => {
    const code = { kind: "code", link: "4XH2K-9MQ7R" };
    expect(detectSpaceInviteLinkMessage("https://yapp.contact/space#4XH2K-9MQ7R")).toEqual(code);
    expect(detectSpaceInviteLinkMessage("https://yapp.contact/space#4xh2k9mq7r")).toEqual(code);
    expect(detectSpaceInviteLinkMessage("yapp.contact/space/#4XH2K-9MQ7R")).toEqual(code);
    expect(detectSpaceInviteLinkMessage(`https://yapp.contact/space#${inviteLink}`)).toEqual({
      kind: "invite",
      link: inviteLink,
    });
    // A friend's code under the bare `#` adds a friend; a cut code is no link.
    expect(detectSpaceInviteLinkMessage("https://yapp.contact/space#4XH2K-9MQ7")).toBeNull();
  });

  it("reads a text as an invitation only when it is nothing but the link", () => {
    expect(detectSpaceInviteLinkMessage(`join my space: ${inviteLink}`)).toBeNull();
    expect(detectSpaceInviteLinkMessage(`${inviteLink} thanks!`)).toBeNull();
  });

  it("rejects an invalid link body and ordinary text alike", () => {
    expect(detectSpaceInviteLinkMessage("yapinvite1:not base64url!")).toBeNull();
    expect(detectSpaceInviteLinkMessage("hello there")).toBeNull();
    expect(detectSpaceInviteLinkMessage("")).toBeNull();
  });
});
