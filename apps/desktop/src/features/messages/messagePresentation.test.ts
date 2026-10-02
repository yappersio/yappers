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
  const inviteLink = `hubinvite1:${"A".repeat(20)}`;
  const joinLink = `hubjoin1:${"B".repeat(20)}`;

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

  it("recognizes the iroh-hub://spaces/join deep-link form and extracts its wrapped link", () => {
    expect(
      detectSpaceInviteLinkMessage(
        `iroh-hub://spaces/join?link=${inviteLink}`,
      ),
    ).toEqual({ kind: "invite", link: inviteLink });
    expect(
      detectSpaceInviteLinkMessage(`iroh-hub://spaces/join?link=${joinLink}`),
    ).toEqual({ kind: "join", link: joinLink });
  });

  it("reads a text as an invitation only when it is nothing but the link", () => {
    expect(detectSpaceInviteLinkMessage(`join my space: ${inviteLink}`)).toBeNull();
    expect(detectSpaceInviteLinkMessage(`${inviteLink} thanks!`)).toBeNull();
  });

  it("rejects an invalid link body and ordinary text alike", () => {
    expect(detectSpaceInviteLinkMessage("hubinvite1:not base64url!")).toBeNull();
    expect(detectSpaceInviteLinkMessage("hello there")).toBeNull();
    expect(detectSpaceInviteLinkMessage("")).toBeNull();
  });
});
