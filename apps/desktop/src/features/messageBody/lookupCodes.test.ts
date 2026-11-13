import { describe, expect, it } from "vitest";

import { withoutLookupCodes } from "./lookupCodes";

const body = "AAAQEAYEAUDAOCAJBIFQYDIOB4";
const code = `YAPPERS:${body}`;
const link = `https://yappers.io/#${body}`;
const labels = { code: "Code", friendCode: "Friend code" };

describe("lookup codes in text", () => {
  it("reads a raw code and the link spelling as their own words", () => {
    expect(withoutLookupCodes(code, labels)).toBe("Code");
    expect(withoutLookupCodes(link, labels)).toBe("Friend code");
    expect(withoutLookupCodes(`yappers.io/#${body}`, labels)).toBe("Friend code");
  });

  it("finds a code with whitespace inside its prefix, which the code field drops", () => {
    for (const text of [
      `YAPPERS : ${body}`,
      `YAP PERS:\n${body}`,
      `ya ppers : ${body}`,
      `https ://yap pers.io/# ${body}`,
    ]) {
      expect(withoutLookupCodes(text, labels)).not.toContain(body);
    }
  });

  it("finds a code glued to the word before it", () => {
    expect(withoutLookupCodes(`joinx${code}`, labels)).toBe("joinxCode");
    expect(withoutLookupCodes(`x${link}`, labels)).toBe("xFriend code");
  });

  it("keeps the words and punctuation around the code", () => {
    expect(withoutLookupCodes(`code ${code}, then talk`, labels)).toBe("code Code, then talk");
    expect(withoutLookupCodes(`(${link})`, labels)).toBe("(Friend code)");
  });

  it("leaves a longer run alone rather than hiding only its first 26 characters", () => {
    expect(withoutLookupCodes(`${code}X`, labels)).toBe(`${code}X`);
    expect(withoutLookupCodes(`YAPPERS:${body}${body}`, labels)).toContain(body);
  });

  it("leaves text without a whole code as it is", () => {
    expect(withoutLookupCodes("YAPPERS:", labels)).toBe("YAPPERS:");
    expect(withoutLookupCodes("just a message", labels)).toBe("just a message");
  });
});
