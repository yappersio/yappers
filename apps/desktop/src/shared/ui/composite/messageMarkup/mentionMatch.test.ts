import { describe, expect, it } from "vitest";

import { mentionsName } from "../../../../app/notifications/mentions";

import {
  buildMentionDirectory,
  EMPTY_MENTION_DIRECTORY,
  findMentions,
  type MentionDirectory,
} from "./mentionMatch";

const directory = (names: string[], selfNames: string[] = []): MentionDirectory =>
  buildMentionDirectory(names, selfNames);

/** The mentions found in `text`, as the text each covers. */
function covered(text: string, names: string[], selfNames: string[] = []): string[] {
  const spans = findMentions(text, directory(names, selfNames));
  return spans.map((span) => text.slice(span.start, span.end));
}

describe("findMentions", () => {
  it("finds a name after an @, in either case", () => {
    expect(covered("hi @Deniz, are you there?", ["Deniz"])).toEqual(["@Deniz"]);
    expect(covered("hi @DENIZ", ["Deniz"])).toEqual(["@DENIZ"]);
    expect(covered("@deniz", ["DENIZ"])).toEqual(["@deniz"]);
  });

  it("ignores accents and reads the Turkish dotless i as an i", () => {
    expect(covered("@cagri please", ["\u{c7}a\u{11f}r\u{131}"])).toEqual(["@cagri"]);
    expect(covered("@\u{c7}A\u{11e}RI", ["\u{c7}a\u{11f}r\u{131}"])).toEqual(["@\u{c7}A\u{11e}RI"]);
    expect(covered("@Ilker", ["\u{130}lker"])).toEqual(["@Ilker"]);
  });

  it("takes the longest name that fits, and names with spaces whole", () => {
    expect(covered("@Deniz Aydin said", ["Deniz", "Deniz Aydin"])).toEqual(["@Deniz Aydin"]);
    expect(covered("@Deniz said", ["Deniz", "Deniz Aydin"])).toEqual(["@Deniz"]);
    expect(covered("@Deniz   Aydin", ["Deniz Aydin"])).toEqual(["@Deniz   Aydin"]);
  });

  it("wants a word boundary on both sides", () => {
    expect(covered("mail@caner.test", ["caner"])).toEqual([]);
    expect(covered("@Canerlar", ["Caner"])).toEqual([]);
    expect(covered("caner@Caner", ["Caner"])).toEqual([]);
    expect(covered("(@Caner)", ["Caner"])).toEqual(["@Caner"]);
    expect(covered("@Caner's", ["Caner"])).toEqual(["@Caner"]);
    expect(covered("@Caner'e", ["Caner"])).toEqual(["@Caner"]);
    expect(covered("hi.@Caner", ["Caner"])).toEqual([]);
    expect(covered("@Caner.", ["Caner"])).toEqual(["@Caner"]);
  });

  it("finds several mentions, and none for a name too short or unknown", () => {
    expect(covered("@Aiko and @Kenji, meet @Aiko", ["Aiko", "Kenji"])).toEqual([
      "@Aiko",
      "@Kenji",
      "@Aiko",
    ]);
    expect(covered("@a", ["a"])).toEqual([]);
    expect(covered("@Nobody", ["Aiko"])).toEqual([]);
    expect(covered("@ Aiko", ["Aiko"])).toEqual([]);
    expect(covered("no at sign", ["Aiko"])).toEqual([]);
    expect(findMentions("@Aiko", EMPTY_MENTION_DIRECTORY)).toEqual([]);
  });

  it("marks the reader's own names", () => {
    const mine = directory(["Aiko", "Deniz Aydin"], ["Deniz Aydin"]);
    const selves = findMentions("@Aiko @Deniz Aydin", mine).map((span) => span.self);
    expect(selves).toEqual([false, true]);
    // The reader's profile name counts even when the Space's member list does not hold it.
    expect(findMentions("@Emre", directory([], ["Emre"])).map((span) => span.self)).toEqual([true]);
  });

  it("handles names with characters outside the basic plane", () => {
    expect(covered("@\u{1f600}fan and more", ["\u{1f600}fan"])).toEqual(["@\u{1f600}fan"]);
    expect(covered("@x\u{1f600}", ["x\u{1f600}"])).toEqual(["@x\u{1f600}"]);
  });

  it("reads at most a bounded number of @ signs, quickly", () => {
    const text = "@a ".repeat(5_000) + "@Aiko";
    const started = Date.now();
    findMentions(text, directory(["Aiko"]));
    expect(Date.now() - started).toBeLessThan(500);
  });

  it("agrees with the notification's own reading on which texts mention a name", () => {
    const names = ["Caner", "\u{c7}a\u{11f}r\u{131}", "Deniz Aydin"];
    const texts = [
      "hi @Caner",
      "mail@caner.test",
      "@Canerlar",
      "@cagri!",
      "@Deniz Aydin.",
      "@Deniz",
      "no mention",
      "(@Caner)",
      "@Caner'e",
      "caner@Caner",
      "@\u{c7}A\u{11e}RI",
    ];
    for (const text of texts) {
      const expected = names.some((name) => mentionsName(text, name));
      expect(findMentions(text, directory(names)).length > 0, text).toBe(expected);
    }
  });
});
