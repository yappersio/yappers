import { describe, expect, it } from "vitest";

import { mentionsAny, mentionsName } from "./mentions";

describe("mentionsName", () => {
  it("finds @ and the whole name", () => {
    expect(mentionsName("hey @Caner, look", "Caner")).toBe(true);
    expect(mentionsName("@Caner", "Caner")).toBe(true);
    expect(mentionsName("thanks @Caner!", "Caner")).toBe(true);
    expect(mentionsName("ping (@Caner)", "Caner")).toBe(true);
  });

  it("ignores case", () => {
    expect(mentionsName("hey @CANER", "Caner")).toBe(true);
    expect(mentionsName("hey @caner", "CANER")).toBe(true);
  });

  it("ignores accents and combining marks on either side", () => {
    // A typed "cagri" for a name with a cedilla, a breve and the Turkish dotless i.
    expect(mentionsName("hey @cagri", "\u{c7}a\u{11f}r\u{131}")).toBe(true);
    expect(mentionsName("hey @\u{c7}a\u{11f}r\u{131}", "Cagri")).toBe(true);
    expect(mentionsName("hey @irem", "\u{130}rem")).toBe(true);
    expect(mentionsName("hey @\u{130}REM", "irem")).toBe(true);
    // A decomposed accent (e + combining acute) is the same as the composed one.
    expect(mentionsName("hey @cafe\u{301}", "Caf\u{e9}")).toBe(true);
  });

  it("needs a name with a space in it whole", () => {
    expect(mentionsName("hey @Caner Yilmaz please", "Caner Yilmaz")).toBe(true);
    expect(mentionsName("hey @Caner  Yilmaz", "Caner Yilmaz")).toBe(true);
    expect(mentionsName("hey @Caner please", "Caner Yilmaz")).toBe(false);
  });

  it("needs the @: the name alone is not a mention", () => {
    expect(mentionsName("Caner, look", "Caner")).toBe(false);
    expect(mentionsName("hey Caner", "Caner")).toBe(false);
  });

  it("does not take a longer name for a mention of a shorter one", () => {
    expect(mentionsName("hey @Canerlar", "Caner")).toBe(false);
    expect(mentionsName("hey @Caner2", "Caner")).toBe(false);
    expect(mentionsName("hey @Caner_x", "Caner")).toBe(false);
  });

  it("takes a suffix after an apostrophe or a punctuation mark", () => {
    expect(mentionsName("hey @Caner'e soru", "Caner")).toBe(true);
    expect(mentionsName("hey @Caner.", "Caner")).toBe(true);
    expect(mentionsName("hey @Caner\u{2019}s", "Caner")).toBe(true);
  });

  it("does not take an address for a mention", () => {
    expect(mentionsName("mail me: john@caner.test", "Caner")).toBe(false);
    expect(mentionsName("x.@Caner", "Caner")).toBe(false);
    expect(mentionsName("a_@Caner", "Caner")).toBe(false);
  });

  it("finds a later mention after an address", () => {
    expect(mentionsName("john@caner.test and @Caner", "Caner")).toBe(true);
  });

  it("ignores names too short to be a mention", () => {
    expect(mentionsName("hey @a", "a")).toBe(false);
    expect(mentionsName("hey @", "")).toBe(false);
    expect(mentionsName("hey @ ", "  ")).toBe(false);
  });

  it("does not match across lines by accident", () => {
    expect(mentionsName("first line\n@Caner\nsecond", "Caner")).toBe(true);
    expect(mentionsName("@\nCaner", "Caner")).toBe(false);
  });
});

describe("mentionsAny", () => {
  it("is true when any name is mentioned", () => {
    expect(mentionsAny("hi @Caner", ["Someone", "Caner"])).toBe(true);
    expect(mentionsAny("hi @Alias", ["Caner", "Alias"])).toBe(true);
  });

  it("skips missing and blank names", () => {
    expect(mentionsAny("hi @Caner", [null, undefined, "", "Caner"])).toBe(true);
    expect(mentionsAny("hi @Caner", [null, undefined, ""])).toBe(false);
    expect(mentionsAny("hi @Caner", [])).toBe(false);
  });

  it("is false when nobody is mentioned", () => {
    expect(mentionsAny("hi @Someone", ["Caner", "Alias"])).toBe(false);
  });
});
