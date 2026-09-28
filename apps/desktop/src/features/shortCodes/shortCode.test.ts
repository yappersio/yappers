import { describe, expect, it } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import { friendFieldError } from "../people/PeopleDialogs";

import { formatShortCodeInput, isInlineCodeError, parseInviteInput } from "./shortCode";

describe("formatShortCodeInput: a code as it is typed", () => {
  it("uppercases and groups a friend code 5 + 5, and a Space code 4 + 4", () => {
    expect(formatShortCodeInput("4xh2k9mq7r", "friend")).toBe("4XH2K-9MQ7R");
    expect(formatShortCodeInput("7k2p9qxm", "space")).toBe("7K2P-9QXM");
  });

  it("adds the dash only once the first group is full", () => {
    expect(formatShortCodeInput("7k2", "space")).toBe("7K2");
    expect(formatShortCodeInput("7k2p", "space")).toBe("7K2P");
    expect(formatShortCodeInput("7k2p9", "space")).toBe("7K2P-9");
    expect(formatShortCodeInput("4xh2k", "friend")).toBe("4XH2K");
    expect(formatShortCodeInput("4xh2k9", "friend")).toBe("4XH2K-9");
  });

  it("drops a typed dash at the group's end, so deleting past it never sticks", () => {
    expect(formatShortCodeInput("7K2P-", "space")).toBe("7K2P");
  });

  it("reads I and L as 1 and O as 0, and ignores spaces and stray dashes", () => {
    expect(formatShortCodeInput("7k2p 9qxm", "space")).toBe("7K2P-9QXM");
    expect(formatShortCodeInput("ol-il 9-q", "space")).toBe("0111-9Q");
  });

  it("leaves a long invite exactly as pasted", () => {
    const invite = "hubfriend2:Abc_def-123";
    expect(formatShortCodeInput(invite, "friend")).toBe(invite);
    expect(formatShortCodeInput("hubjoin1:xYz", "space")).toBe("hubjoin1:xYz");
  });

  it("shows code-like text longer than any code without a dash", () => {
    expect(formatShortCodeInput("4xh2k-9mq7r-z", "friend")).toBe("4XH2K9MQ7RZ");
  });
});

describe("parseInviteInput: what a submitted field holds", () => {
  it("tells a code of either length from a long invite", () => {
    expect(parseInviteInput(" 4xh2k 9mq7r ")).toEqual({ kind: "code", code: "4XH2K-9MQ7R" });
    expect(parseInviteInput("7K2P-9QXM")).toEqual({ kind: "code", code: "7K2P-9QXM" });
    expect(parseInviteInput(" hubfriend2:abc ")).toEqual({ kind: "long", text: "hubfriend2:abc" });
  });

  it("refuses code-like text of another length as malformed, and knows an empty field", () => {
    expect(parseInviteInput("7K2P-9Q")).toEqual({ kind: "malformed" });
    expect(parseInviteInput("4XH2K-9MQ7R-1")).toEqual({ kind: "malformed" });
    expect(parseInviteInput("   ")).toEqual({ kind: "empty" });
  });
});

describe("a code's failures, in words", () => {
  const CODES = ["code_malformed", "code_not_found", "code_expired", "code_unreachable"];

  it("keeps a code's own failures in the field and every other one in the dialog", () => {
    for (const code of [...CODES, "code_wrong_kind"]) expect(isInlineCodeError(code)).toBe(true);
    expect(isInlineCodeError("member_friend_code_unavailable")).toBe(false);
    expect(isInlineCodeError("friend_network_unavailable")).toBe(false);
  });

  it("says each code failure plainly in People and in Spaces, in English and Turkish", () => {
    expect(enCatalog.people.error("code_not_found")).toBe(
      "No one shares this code. Check it and try again.",
    );
    expect(enCatalog.scopedSpaces.errorMessage("code_expired")).toBe(
      "This code has expired. Ask for a new one.",
    );
    expect(enCatalog.people.error("code_unreachable")).toContain("Try again");
    for (const catalog of [enCatalog, trCatalog]) {
      const generic = catalog.people.error("something_else");
      for (const code of [...CODES, "member_friend_code_unavailable", "space_codes_full"]) {
        expect(catalog.people.error(code)).not.toBe(generic);
        expect(catalog.scopedSpaces.errorMessage(code)).toBe(catalog.people.error(code));
      }
    }
  });

  it("names where a code of the other kind belongs", () => {
    const text = enCatalog.people;
    const codes = enCatalog.shortCodes;
    expect(friendFieldError("code_wrong_kind", text, codes)).toBe(
      "That's a Space code. Use it in Join with a code or link.",
    );
    expect(friendFieldError("code_expired", text, codes)).toBe(text.error("code_expired"));
  });
});
