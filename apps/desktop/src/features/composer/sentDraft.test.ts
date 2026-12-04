import { describe, expect, it } from "vitest";

import { holdsSentDraft } from "./sentDraft";

describe("holdsSentDraft", () => {
  it("is the sent message while the field holds exactly it", () => {
    expect(holdsSentDraft("hello", "hello")).toBe(true);
  });

  it("still is when a keyboard added a line break or a space after Enter", () => {
    expect(holdsSentDraft("hello", "hello\n")).toBe(true);
    expect(holdsSentDraft("hello", " hello ")).toBe(true);
  });

  it("is not once the next message has begun", () => {
    expect(holdsSentDraft("hello", "hello wor")).toBe(false);
    expect(holdsSentDraft("hello", "x")).toBe(false);
    expect(holdsSentDraft("hello", "")).toBe(false);
  });

  it("never treats a blank draft as a sent one unless it is equal", () => {
    expect(holdsSentDraft("  ", "\n")).toBe(false);
  });
});
