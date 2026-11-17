import { describe, expect, it } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import { friendFieldError } from "../people/PeopleDialogs";

import {
  formatShortCodeInput,
  isInlineCodeError,
  parseInviteInput,
  shareCodeFromLink,
  shareLinkFor,
  shortCodeCaret,
} from "./shortCode";

describe("formatShortCodeInput: a code as it is typed", () => {
  it("uppercases and groups a code 5 + 5", () => {
    expect(formatShortCodeInput("4xh2k9mq7r")).toBe("4XH2K-9MQ7R");
  });

  it("adds the dash only once the first group is full", () => {
    expect(formatShortCodeInput("4xh")).toBe("4XH");
    expect(formatShortCodeInput("4xh2k")).toBe("4XH2K");
    expect(formatShortCodeInput("4xh2k9")).toBe("4XH2K-9");
  });

  it("keeps a dash or space typed right after the first group, so typing the dash works", () => {
    expect(formatShortCodeInput("4XH2K-")).toBe("4XH2K-");
    expect(formatShortCodeInput("4xh2k ")).toBe("4XH2K-");
    // One dash, however many separators were typed.
    expect(formatShortCodeInput("4XH2K- -")).toBe("4XH2K-");
  });

  it("shows a dash typed anywhere else as nothing, for it is only a separator there", () => {
    expect(formatShortCodeInput("-")).toBe("");
    expect(formatShortCodeInput("4X-")).toBe("4X");
    expect(formatShortCodeInput("4X-H2")).toBe("4XH2");
    expect(formatShortCodeInput("4XH2-")).toBe("4XH2");
  });

  it("takes a code typed key by key, the dash included, as the field would show it", () => {
    // Each key lands after what the field shows, which is what the change event carries.
    const typeInto = (keys: string) =>
      [...keys].reduce((shown, key) => formatShortCodeInput(shown + key), "");
    expect(typeInto("4xh2k-9mq7r")).toBe("4XH2K-9MQ7R");
    expect(typeInto("4xh2k 9mq7r")).toBe("4XH2K-9MQ7R");
    // The dash is on screen the moment it is typed, and the next key follows it.
    expect(typeInto("4xh2k-")).toBe("4XH2K-");
    expect(typeInto("4xh2k-9")).toBe("4XH2K-9");
    // Uppercase, I and L as 1 and O as 0 apply as each key lands.
    expect(typeInto("oil9q-xm")).toBe("0119Q-XM");
  });

  it("takes a code off key by key too, the dash going with its own backspace", () => {
    // A backspace leaves the shown text without its last character.
    const shown = formatShortCodeInput("4xh2k-9");
    expect(shown).toBe("4XH2K-9");
    const withDash = formatShortCodeInput(shown.slice(0, -1));
    expect(withDash).toBe("4XH2K-");
    expect(formatShortCodeInput(withDash.slice(0, -1))).toBe("4XH2K");
  });

  it("reads I and L as 1 and O as 0, and ignores spaces and stray dashes", () => {
    expect(formatShortCodeInput("4xh2k 9mq7r")).toBe("4XH2K-9MQ7R");
    expect(formatShortCodeInput("ol-il 9-q")).toBe("01119-Q");
  });

  it("takes the dashes and spaces a paste brings, and shows the plain dash", () => {
    expect(formatShortCodeInput("4XH2K\u20139MQ7R")).toBe("4XH2K-9MQ7R"); // en dash
    expect(formatShortCodeInput("4XH2K\u20149MQ7R")).toBe("4XH2K-9MQ7R"); // em dash
    expect(formatShortCodeInput("4XH2K\u20119MQ7R")).toBe("4XH2K-9MQ7R"); // non-breaking hyphen
    expect(formatShortCodeInput("4XH2K\u00a09MQ7R")).toBe("4XH2K-9MQ7R"); // no-break space
    expect(formatShortCodeInput("4XH2K\u2013")).toBe("4XH2K-");
  });

  it("leaves a long invite and a permanent code exactly as pasted", () => {
    for (const text of ["hubfriend1:Abc_def-123", "yapjoin1:xYz", "yappers:aaaq-eaye"]) {
      expect(formatShortCodeInput(text)).toBe(text);
    }
  });

  it("shows code-like text longer than any code without a dash", () => {
    expect(formatShortCodeInput("4xh2k-9mq7r-z")).toBe("4XH2K9MQ7RZ");
  });
});

describe("shareLinkFor: one link for every shared code", () => {
  it("puts a short code and a long invite in the fragment exactly as they stand", () => {
    expect(shareLinkFor("4XH2K-9MQ7R")).toBe("https://yapp.contact/#4XH2K-9MQ7R");
    expect(shareLinkFor("hubfriend1:Abc_123")).toBe("https://yapp.contact/#hubfriend1:Abc_123");
    expect(shareLinkFor("yapjoin1:Abc_123")).toBe("https://yapp.contact/#yapjoin1:Abc_123");
  });

  it("drops a lookup code's YAPPERS: prefix, leaving its 26-character body", () => {
    expect(shareLinkFor("YAPPERS:AAAQEAYEAUDAOCAJBIFQYDIOB4")).toBe(
      "https://yapp.contact/#AAAQEAYEAUDAOCAJBIFQYDIOB4",
    );
  });
});

describe("shareCodeFromLink: the raw code a yapp.contact link carries", () => {
  it("reads the fragment with or without a scheme, in any case", () => {
    for (const text of [
      "https://yapp.contact/#4XH2K-9MQ7R",
      "http://yapp.contact/#4XH2K-9MQ7R",
      "yapp.contact/#4XH2K-9MQ7R",
      "HTTPS://YAPP.CONTACT/#4XH2K-9MQ7R",
      " https://yapp.contact/#4XH2K-9MQ7R ",
    ]) {
      expect(shareCodeFromLink(text)).toBe("4XH2K-9MQ7R");
    }
  });

  it("says an empty fragment is a link with no code, and refuses another host or a path", () => {
    expect(shareCodeFromLink("https://yapp.contact/#")).toBe("");
    expect(shareCodeFromLink("https://yappers.io/#4XH2K-9MQ7R")).toBeNull();
    expect(shareCodeFromLink("https://yapp.contact/c/4XH2K-9MQ7R")).toBeNull();
    expect(shareCodeFromLink("https://example.org/#4XH2K-9MQ7R")).toBeNull();
  });
});

describe("parseInviteInput: what a submitted field holds", () => {
  it("tells a code from a long invite or a permanent code", () => {
    expect(parseInviteInput(" 4xh2k 9mq7r ")).toEqual({ kind: "code", code: "4XH2K-9MQ7R" });
    expect(parseInviteInput(" hubfriend1:abc ")).toEqual({ kind: "long", text: "hubfriend1:abc" });
    expect(parseInviteInput("yapjoin1:abc")).toEqual({ kind: "long", text: "yapjoin1:abc" });
  });

  it("reads a lookup code in any case, spacing or link spelling, in its canonical form", () => {
    const code = "YAPPERS:AAAQEAYEAUDAOCAJBIFQYDIOB4";
    for (const text of [code, ` ${code.toLowerCase()} `, "YAPPERS: AAAQ EAYE AUDA OCAJ BIFQ YDIO B4", "https://yapp.contact/#AAAQEAYEAUDAOCAJBIFQYDIOB4", "yapp.contact/#aaaqeayeaudaocajbifqydiob4", "https://yapp.contact/#YAPPERS:AAAQEAYEAUDAOCAJBIFQYDIOB4"]) {
      expect(parseInviteInput(text)).toEqual({ kind: "code", code });
    }
  });

  it("reads a short code or a long invite through its link, stripped to the raw code", () => {
    expect(parseInviteInput("https://yapp.contact/#4xh2k-9mq7r")).toEqual({ kind: "code", code: "4XH2K-9MQ7R" });
    expect(parseInviteInput("https://yapp.contact/#hubfriend1:Abc_123")).toEqual({ kind: "long", text: "hubfriend1:Abc_123" });
    expect(parseInviteInput("yapp.contact/#yapjoin1:Abc_123")).toEqual({ kind: "long", text: "yapjoin1:Abc_123" });
    expect(parseInviteInput("https://yapp.contact/#")).toEqual({ kind: "malformed" });
  });

  it("refuses a cut, long or mistyped lookup code without a call", () => {
    for (const text of ["YAPPERS:", "YAPPERS:AAAQEAYEAUDAOCAJBIFQYDIOB", "YAPPERS:AAAQEAYEAUDAOCAJBIFQYDIOB4A", "YAPPERS:AAAQEAYEAUDAOCAJBIFQYDIOB1", "YAPPERS:AAAQEAYEAUDAOCAJBIFQYDIOB5", "https://yapp.contact/#abc"]) {
      expect(parseInviteInput(text)).toEqual({ kind: "malformed" });
    }
    // The app's own open-intent scheme is no code.
    expect(parseInviteInput("yappers://spaces/join?link=yapjoin1%3AAbc").kind).toBe("long");
    // The code only ever rides in the fragment, never a path.
    expect(parseInviteInput("https://yapp.contact/c/AAAQEAYEAUDAOCAJBIFQYDIOB4").kind).toBe("long");
  });

  it("refuses code-like text of another length as malformed, and knows an empty field", () => {
    expect(parseInviteInput("7K2P-9QXM")).toEqual({ kind: "malformed" });
    expect(parseInviteInput("4XH2K-9MQ7")).toEqual({ kind: "malformed" });
    expect(parseInviteInput("4XH2K-9MQ7R-1")).toEqual({ kind: "malformed" });
    expect(parseInviteInput("4XH2K-")).toEqual({ kind: "malformed" });
    expect(parseInviteInput("   ")).toEqual({ kind: "empty" });
  });

  it("hands on a code typed with any dash or space in its displayed form", () => {
    expect(parseInviteInput("4xh2k\u20139mq7r")).toEqual({ kind: "code", code: "4XH2K-9MQ7R" });
    expect(parseInviteInput("4xh2k 9mq7r")).toEqual({ kind: "code", code: "4XH2K-9MQ7R" });
    expect(parseInviteInput("oil9q-xm1ab")).toEqual({ kind: "code", code: "0119Q-XM1AB" });
  });
});

describe("a code's failures, in words", () => {
  const CODES = ["code_malformed", "code_not_found", "code_expired", "code_unreachable"];

  it("keeps a code's own failures in the field and every other one in the dialog", () => {
    for (const code of [...CODES, "code_wrong_kind", "code_target_changed"]) {
      expect(isInlineCodeError(code)).toBe(true);
    }
    expect(isInlineCodeError("member_friend_code_unavailable")).toBe(true);
    expect(isInlineCodeError("member_unreachable")).toBe(false);
    expect(isInlineCodeError("friend_network_unavailable")).toBe(false);
  });

  it("says each code failure plainly in People and in Spaces, in English and Turkish", () => {
    expect(enCatalog.people.error("code_not_found")).toBe(
      "No one shares this code. Check it and try again.",
    );
    expect(enCatalog.scopedSpaces.errorMessage("code_expired")).toBe(
      "This code has expired. Ask for a new one.",
    );
    expect(enCatalog.people.error("code_unreachable")).toMatch(/try again/i);
    for (const catalog of [enCatalog, trCatalog]) {
      const generic = catalog.people.error("something_else");
      for (const code of [
        ...CODES,
        "code_target_changed",
        "member_friend_code_unavailable",
        "member_unreachable",
        "member_invite_timeout",
        "member_friend_requests_refused",
        "member_invite_busy",
        "space_codes_full",
      ]) {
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
  function edit(shown: string, at: number, insert: string, remove = 0) {
    const typed = shown.slice(0, at) + insert + shown.slice(at + remove);
    const next = formatShortCodeInput(typed);
    return { typed, next, caret: shortCodeCaret(typed, at + insert.length, next) };
  }

  /** How many characters of the code (not a dash or a space) stand before `caret`. */
  const codeBefore = (text: string, caret: number) => text.slice(0, caret).replace(/[-\s]/gu, "").length;

  it("keeps the caret beside a character typed in the middle of a code", () => {
    // ABCDE-FGH, an X typed after C: the groups move, the caret stays after the X.
    const { next, caret } = edit("ABCDE-FGH", 3, "X");
    expect(next).toBe("ABCXD-EFGH");
    expect(caret).toBe(4);
  });

  it("keeps the caret where a character was deleted from the middle", () => {
    // ABCDE-FGHJK, the C deleted: the dash moves, the caret stays between B and D.
    const { next, caret } = edit("ABCDE-FGHJK", 2, "", 1);
    expect(next).toBe("ABDEF-GHJK");
    expect(caret).toBe(2);
  });

  it("keeps the caret after a character typed at the end of the first group of a full code", () => {
    // ABCDE|-FGHJK, an X typed there: the code grows past 10 characters, the dash goes, and the
    // caret stays after the X.
    const { next, caret } = edit("ABCDE-FGHJK", 5, "X");
    expect(next).toBe("ABCDEXFGHJK");
    expect(caret).toBe(6);
  });

  it("leaves the caret where it was when the formatting changed nothing", () => {
    expect(shortCodeCaret("ABCDE-FGH", 9, "ABCDE-FGH")).toBe(9);
    expect(shortCodeCaret("ABCDE-FGH", 3, "ABCDE-FGH")).toBe(3);
    // A long invite is left as typed, and so is its caret.
    expect(shortCodeCaret("yapinvite1:abc", 4, "yapinvite1:abc")).toBe(4);
  });

  it("follows a lowercase letter typed in the middle that the field makes uppercase", () => {
    const { next, caret } = edit("ABCDE-FGH", 7, "z");
    expect(next).toBe("ABCDE-FZGH");
    expect(caret).toBe(8);
  });

  it("puts the caret after the dash a person just typed, not before it", () => {
    // "ABCDE" then a dash: the field keeps the dash as typed, so the caret is where it was.
    const dash = edit("ABCDE", 5, "-");
    expect(dash.next).toBe("ABCDE-");
    expect(dash.caret).toBe(6);
    // A space typed inside a group is only a separator: it shows as nothing, and the caret stays.
    const spaced = edit("ABCD", 2, " ");
    expect(spaced.next).toBe("ABCD");
    expect(spaced.caret).toBe(2);
    // A dash typed where the field draws one of its own is passed over.
    expect(shortCodeCaret("ABC-DEFGHJ", 4, "ABC-DEFGHJ")).toBe(4);
    expect(shortCodeCaret("ABCDE-FGHJ-", 11, "ABCDE-FGHJ")).toBe(10);
  });

  it("takes a caret after a paste to the end of what was pasted", () => {
    const typed = "abcde fghjk";
    const next = formatShortCodeInput(typed);
    expect(next).toBe("ABCDE-FGHJK");
    expect(shortCodeCaret(typed, typed.length, next)).toBe(next.length);
  });

  it("keeps the number of code characters before the caret at every edit of a code", () => {
    const code = "ABCDE-FGHJK";
    for (let at = 0; at <= code.length; at += 1) {
      const inserted = edit(code, at, "K");
      expect(codeBefore(inserted.next, inserted.caret), `insert at ${at}`).toBe(
        codeBefore(inserted.typed, at + 1),
      );
      expect(inserted.caret).toBeLessThanOrEqual(inserted.next.length);
      if (at < code.length) {
        const removed = edit(code, at, "", 1);
        expect(codeBefore(removed.next, removed.caret), `delete at ${at}`).toBe(
          codeBefore(removed.typed, at),
        );
        expect(removed.caret).toBeLessThanOrEqual(removed.next.length);
      }
    }
  });
});
