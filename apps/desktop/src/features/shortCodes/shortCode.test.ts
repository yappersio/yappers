import { describe, expect, it } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import { friendFieldError } from "../people/PeopleDialogs";

import {
  formatShortCodeInput,
  isInlineCodeError,
  parseInviteInput,
  shortCodeCaret,
  type ShortCodeKind,
} from "./shortCode";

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

  it("keeps a dash or space typed right after the first group, so typing the dash works", () => {
    expect(formatShortCodeInput("7K2P-", "space")).toBe("7K2P-");
    expect(formatShortCodeInput("7k2p ", "space")).toBe("7K2P-");
    expect(formatShortCodeInput("4xh2k-", "friend")).toBe("4XH2K-");
    expect(formatShortCodeInput("4xh2k ", "friend")).toBe("4XH2K-");
    // One dash, however many separators were typed.
    expect(formatShortCodeInput("7K2P- -", "space")).toBe("7K2P-");
  });

  it("shows a dash typed anywhere else as nothing, for it is only a separator there", () => {
    expect(formatShortCodeInput("-", "space")).toBe("");
    expect(formatShortCodeInput("7K-", "space")).toBe("7K");
    expect(formatShortCodeInput("7K-2P", "space")).toBe("7K2P");
    expect(formatShortCodeInput("4XH2-", "friend")).toBe("4XH2");
  });

  it("takes a code typed key by key, the dash included, as the field would show it", () => {
    // Each key lands after what the field shows, which is what the change event carries.
    const typeInto = (kind: "friend" | "space", keys: string) =>
      [...keys].reduce((shown, key) => formatShortCodeInput(shown + key, kind), "");
    expect(typeInto("space", "7k2p-9qxm")).toBe("7K2P-9QXM");
    expect(typeInto("space", "7k2p 9qxm")).toBe("7K2P-9QXM");
    expect(typeInto("friend", "4xh2k-9mq7r")).toBe("4XH2K-9MQ7R");
    // The dash is on screen the moment it is typed, and the next key follows it.
    expect(typeInto("space", "7k2p-")).toBe("7K2P-");
    expect(typeInto("space", "7k2p-9")).toBe("7K2P-9");
    expect(typeInto("friend", "4xh2k-")).toBe("4XH2K-");
    // Uppercase, I and L as 1 and O as 0 apply as each key lands.
    expect(typeInto("space", "oil9-qxm")).toBe("0119-QXM");
  });

  it("takes a code off key by key too, the dash going with its own backspace", () => {
    // A backspace leaves the shown text without its last character.
    const shown = formatShortCodeInput("7k2p-9", "space");
    expect(shown).toBe("7K2P-9");
    const withDash = formatShortCodeInput(shown.slice(0, -1), "space");
    expect(withDash).toBe("7K2P-");
    expect(formatShortCodeInput(withDash.slice(0, -1), "space")).toBe("7K2P");
  });

  it("reads I and L as 1 and O as 0, and ignores spaces and stray dashes", () => {
    expect(formatShortCodeInput("7k2p 9qxm", "space")).toBe("7K2P-9QXM");
    expect(formatShortCodeInput("ol-il 9-q", "space")).toBe("0111-9Q");
  });

  it("takes the dashes and spaces a paste brings, and shows the plain dash", () => {
    expect(formatShortCodeInput("7K2P–9QXM", "space")).toBe("7K2P-9QXM"); // en dash
    expect(formatShortCodeInput("7K2P—9QXM", "space")).toBe("7K2P-9QXM"); // em dash
    expect(formatShortCodeInput("7K2P‑9QXM", "space")).toBe("7K2P-9QXM"); // non-breaking hyphen
    expect(formatShortCodeInput("4XH2K 9MQ7R", "friend")).toBe("4XH2K-9MQ7R"); // no-break space
    expect(formatShortCodeInput("7K2P–", "space")).toBe("7K2P-");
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
    expect(parseInviteInput("7K2P-")).toEqual({ kind: "malformed" });
    expect(parseInviteInput("   ")).toEqual({ kind: "empty" });
  });

  it("hands on a code typed with any dash or space in its displayed form", () => {
    expect(parseInviteInput("7k2p–9qxm")).toEqual({ kind: "code", code: "7K2P-9QXM" });
    expect(parseInviteInput("4xh2k 9mq7r")).toEqual({ kind: "code", code: "4XH2K-9MQ7R" });
    expect(parseInviteInput("oil9-qxm1")).toEqual({ kind: "code", code: "0119-QXM1" });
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

describe("shortCodeCaret: the caret stays where the person edits (test round 1, B1)", () => {
  /** One keystroke: the text after it, what the field shows of it, and where the caret goes. */
  function edit(kind: ShortCodeKind, shown: string, at: number, insert: string, remove = 0) {
    const typed = shown.slice(0, at) + insert + shown.slice(at + remove);
    const next = formatShortCodeInput(typed, kind);
    return { typed, next, caret: shortCodeCaret(typed, at + insert.length, next) };
  }

  /** How many characters of the code (not a dash or a space) stand before `caret`. */
  const codeBefore = (text: string, caret: number) => text.slice(0, caret).replace(/[-\s]/gu, "").length;

  it("keeps the caret beside a character typed in the middle of a friend code", () => {
    // ABCDE-FGH, an X typed after C: the groups move, the caret stays after the X.
    const { next, caret } = edit("friend", "ABCDE-FGH", 3, "X");
    expect(next).toBe("ABCXD-EFGH");
    expect(caret).toBe(4);
  });

  it("keeps the caret where a character was deleted from the middle", () => {
    // ABCDE-FGHJK, the C deleted: the dash moves, the caret stays between B and D.
    const { next, caret } = edit("friend", "ABCDE-FGHJK", 2, "", 1);
    expect(next).toBe("ABDEF-GHJK");
    expect(caret).toBe(2);
  });

  it("keeps the caret in a Space code too", () => {
    const { next, caret } = edit("space", "ABCD-EFG", 1, "X");
    expect(next).toBe("AXBC-DEFG");
    expect(caret).toBe(2);
  });

  it("keeps the caret after a character typed at the end of the first group of a full code", () => {
    // ABCDE|-FGHJK, an X typed there: the code grows past 10 characters, the dash goes, and the
    // caret stays after the X.
    const { next, caret } = edit("friend", "ABCDE-FGHJK", 5, "X");
    expect(next).toBe("ABCDEXFGHJK");
    expect(caret).toBe(6);
  });

  it("leaves the caret where it was when the formatting changed nothing", () => {
    expect(shortCodeCaret("ABCDE-FGH", 9, "ABCDE-FGH")).toBe(9);
    expect(shortCodeCaret("ABCDE-FGH", 3, "ABCDE-FGH")).toBe(3);
    // A long invite is left as typed, and so is its caret.
    expect(shortCodeCaret("hubinvite1:abc", 4, "hubinvite1:abc")).toBe(4);
  });

  it("follows a lowercase letter typed in the middle that the field makes uppercase", () => {
    const { next, caret } = edit("friend", "ABCDE-FGH", 7, "z");
    expect(next).toBe("ABCDE-FZGH");
    expect(caret).toBe(8);
  });

  it("puts the caret after the dash a person just typed, not before it", () => {
    // "ABCDE" then a dash: the field keeps the dash as typed, so the caret is where it was.
    const dash = edit("friend", "ABCDE", 5, "-");
    expect(dash.next).toBe("ABCDE-");
    expect(dash.caret).toBe(6);
    // A space typed inside a group is only a separator: it shows as nothing, and the caret stays.
    const spaced = edit("friend", "ABCD", 2, " ");
    expect(spaced.next).toBe("ABCD");
    expect(spaced.caret).toBe(2);
    // A dash typed where the field draws one of its own is passed over.
    expect(shortCodeCaret("ABC-DEFGHJ", 4, "ABC-DEFGHJ")).toBe(4);
    expect(shortCodeCaret("ABCDE-FGHJ-", 11, "ABCDE-FGHJ")).toBe(10);
  });

  it("takes a caret after a paste to the end of what was pasted", () => {
    const typed = "abcde fghjk";
    const next = formatShortCodeInput(typed, "friend");
    expect(next).toBe("ABCDE-FGHJK");
    expect(shortCodeCaret(typed, typed.length, next)).toBe(next.length);
  });

  it("keeps the number of code characters before the caret at every edit of a code", () => {
    for (const kind of ["friend", "space"] as const) {
      const code = kind === "friend" ? "ABCDE-FGHJK" : "ABCD-EFGH";
      for (let at = 0; at <= code.length; at += 1) {
        const inserted = edit(kind, code, at, "K");
        expect(codeBefore(inserted.next, inserted.caret), `${kind} insert at ${at}`).toBe(
          codeBefore(inserted.typed, at + 1),
        );
        expect(inserted.caret).toBeLessThanOrEqual(inserted.next.length);
        if (at < code.length) {
          const removed = edit(kind, code, at, "", 1);
          expect(codeBefore(removed.next, removed.caret), `${kind} delete at ${at}`).toBe(
            codeBefore(removed.typed, at),
          );
          expect(removed.caret).toBeLessThanOrEqual(removed.next.length);
        }
      }
    }
  });
});
