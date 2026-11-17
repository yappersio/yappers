import { describe, expect, it } from "vitest";

import { withoutPreviewSecrets } from "./previewText";

const body = "AAAQEAYEAUDAOCAJBIFQYDIOB4";
const code = `YAPPERS:${body}`;
const link = `https://yapp.contact/#${body}`;
const labels = { inviteLink: "Invite link", code: "Code", friendCode: "Friend code" };

describe("chat previews", () => {
  it("reads a direct chat's raw code as a plain code, never a friend code", () => {
    // The same `YAPPERS:` prefix carries a friend code or a Space invite.
    expect(withoutPreviewSecrets(code, labels, true)).toBe("Code");
    expect(withoutPreviewSecrets(code, labels, true)).not.toContain("Friend code");
  });

  it("reads a group's raw code as a Space invite, and the link spelling as a friend code", () => {
    expect(withoutPreviewSecrets(code, labels, false)).toBe("Invite link");
    expect(withoutPreviewSecrets(link, labels, true)).toBe("Friend code");
    expect(withoutPreviewSecrets(link, labels, false)).toBe("Friend code");
  });

  it("hides a Space link and a code with whitespace in its prefix or glued to a word", () => {
    expect(withoutPreviewSecrets(`join yapjoin1:${"A".repeat(40)}`, labels, true)).toBe("join Invite link");
    expect(withoutPreviewSecrets(`YAPPERS : ${body}`, labels, true)).toBe("Code");
    expect(withoutPreviewSecrets(`x${code}`, labels, true)).toBe("xCode");
  });
});
