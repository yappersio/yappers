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

  it("never renders a card for a link merely present in a longer message", () => {
    expect(detectSpaceInviteLinkMessage(`join my space: ${inviteLink}`)).toBeNull();
    expect(detectSpaceInviteLinkMessage(`${inviteLink} thanks!`)).toBeNull();
  });

  it("rejects an invalid link body and ordinary text alike", () => {
    expect(detectSpaceInviteLinkMessage("hubinvite1:not base64url!")).toBeNull();
    expect(detectSpaceInviteLinkMessage("hello there")).toBeNull();
    expect(detectSpaceInviteLinkMessage("")).toBeNull();
  });
});
