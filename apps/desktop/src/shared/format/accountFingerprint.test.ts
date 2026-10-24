import { describe, expect, it } from "vitest";

import { accountFingerprint, accountIdGroups } from "./accountFingerprint";

const AYLA = "ab12cd34ef560718".padEnd(64, "9");

describe("accountFingerprint", () => {
  it("shows the first 16 hex digits in four groups of four, upper case", () => {
    expect(accountFingerprint(AYLA)).toBe("AB12 CD34 EF56 0718");
  });

  it("is the start of the full id, so either checks the other", () => {
    expect(accountIdGroups(AYLA).startsWith(accountFingerprint(AYLA))).toBe(true);
  });

  it("tells apart ids that share their first eight digits", () => {
    const other = "ab12cd34".padEnd(64, "0");
    expect(accountFingerprint(AYLA)).not.toBe(accountFingerprint(other));
  });
});

describe("accountIdGroups", () => {
  it("groups a whole 64-digit id by four", () => {
    const groups = accountIdGroups(AYLA).split(" ");
    expect(groups).toHaveLength(16);
    expect(groups.every((group) => /^[0-9A-F]{4}$/u.test(group))).toBe(true);
  });
});
