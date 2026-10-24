import { describe, expect, it } from "vitest";

import { characterLength, clampCharacters, clampUtf8Bytes, utf8ByteLength } from "./textLimits";

describe("text limits", () => {
  it("counts Turkish letters as two bytes and one character", () => {
    expect(utf8ByteLength("şğü")).toBe(6);
    expect(characterLength("şğü")).toBe(3);
  });

  it("counts an emoji as one character of four bytes", () => {
    expect("😀".length).toBe(2);
    expect(characterLength("a😀")).toBe(2);
    expect(utf8ByteLength("a😀")).toBe(5);
  });

  it("clamps to a byte limit without splitting a character", () => {
    expect(clampUtf8Bytes("abc", 3)).toBe("abc");
    expect(clampUtf8Bytes("aşb", 2)).toBe("a");
    expect(clampUtf8Bytes("aşb", 3)).toBe("aş");
    expect(clampUtf8Bytes("😀😀", 7)).toBe("😀");
    const name = "ş".repeat(60);
    expect(utf8ByteLength(clampUtf8Bytes(name, 100))).toBe(100);
    expect(clampUtf8Bytes(name, 100)).toBe("ş".repeat(50));
  });

  it("clamps to a character limit without splitting a surrogate pair", () => {
    expect(clampCharacters("😀😀😀", 2)).toBe("😀😀");
    expect(clampCharacters("abc", 5)).toBe("abc");
    expect(clampCharacters("abc", 0)).toBe("");
  });
});
