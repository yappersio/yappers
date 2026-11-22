import { describe, expect, it } from "vitest";

import { parseInviteInput } from "../shortCodes/shortCode";

import {
  friendCodeLookup,
  friendCodeToLookUp,
  friendRequestInviteText,
  previewStillShown,
} from "./friendCodePreview";

const OWN = "1".repeat(64);
const AYLA = "ab12cd34".padEnd(64, "0");
const PERMANENT = "YAPPERS:AAAQEAYEAUDAOCAJBIFQYDIOB4";

describe("pasted friend invite links", () => {
  it("unwraps only a validated add-friend destination", () => {
    expect(friendRequestInviteText("yappers://people/add?invite=hubfriend1%3AAbc_123")).toBe("hubfriend1:Abc_123");
    for (const text of ["hubfriend1:Abc_123", "yappers://spaces/join?link=yapjoin1:Abc", "yappers://user@people/add?invite=hubfriend1:Abc", "yappers://people/add?invite=hubfriend1:Abc&extra=1"]) {
      expect(friendRequestInviteText(text)).toBe(text);
    }
  });
});

describe("what Add person looks up first (R-FRIEND-1)", () => {
  it("looks up a short code and a permanent code, and sends a long invite as before", () => {
    expect(friendCodeToLookUp(parseInviteInput(" 4xh2k 9mq7r "))).toBe("4XH2K-9MQ7R");
    expect(friendCodeToLookUp(parseInviteInput(` ${PERMANENT} `))).toBe(PERMANENT);
    expect(friendCodeToLookUp(parseInviteInput(PERMANENT.toLowerCase()))).toBe(PERMANENT);
    expect(friendCodeToLookUp(parseInviteInput("https://yapp.contact/#AAAQEAYEAUDAOCAJBIFQYDIOB4"))).toBe(PERMANENT);
    expect(friendCodeToLookUp(parseInviteInput(PERMANENT.slice(0, -2)))).toBeNull();
    expect(friendCodeToLookUp(parseInviteInput("hubfriend1:abc"))).toBeNull();
    expect(friendCodeToLookUp(parseInviteInput(""))).toBeNull();
    expect(friendCodeToLookUp(parseInviteInput("4XH2K-9MQ7"))).toBeNull();
  });
});

describe("what a looked-up code shows", () => {
  it("shows a friend code's owner with the name they signed, or none", () => {
    for (const displayName of ["Ayla", null]) {
      expect(
        friendCodeLookup(
          "4XH2K-9MQ7R",
          { kind: "friend", accountId: AYLA, displayName, requestNeedsWork: true },
          OWN,
        ),
      ).toEqual({
        kind: "preview",
        preview: { code: "4XH2K-9MQ7R", accountId: AYLA, displayName, requestNeedsWork: true },
      });
    }
  });

  it("refuses a Space code and the person's own code in the field, sending nothing", () => {
    for (const kind of ["space_invite", "space_join"] as const) {
      expect(friendCodeLookup("4XH2K-9MQ7R", { kind, spaceId: AYLA }, OWN)).toEqual({
        kind: "refused",
        errorCode: "code_wrong_kind",
      });
    }
    expect(
      friendCodeLookup("4XH2K-9MQ7R", { kind: "friend", accountId: OWN, displayName: "Me", requestNeedsWork: false }, OWN),
    ).toEqual({ kind: "refused", errorCode: "own_friend_code" });
  });

  it("keeps a preview only while the field holds the code it was made of", () => {
    const preview = { code: "4XH2K-9MQ7R", accountId: AYLA, displayName: "Ayla", requestNeedsWork: false };
    expect(previewStillShown(preview, parseInviteInput("4xh2k9mq7r"))).toBe(true);
    expect(previewStillShown(preview, parseInviteInput("4XH2K-9MQ7S"))).toBe(false);
    expect(previewStillShown(preview, parseInviteInput("4XH2K-9MQ7"))).toBe(false);
    expect(previewStillShown(null, parseInviteInput("4XH2K-9MQ7R"))).toBe(false);
    const permanent = { code: PERMANENT, accountId: AYLA, displayName: null, requestNeedsWork: false };
    expect(previewStillShown(permanent, parseInviteInput(PERMANENT))).toBe(true);
  });
});
