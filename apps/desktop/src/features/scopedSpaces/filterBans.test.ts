import { describe, expect, it } from "vitest";

import type { ScopedSpaceBan } from "../../bridge/scopedModerationBridge";

import { filterBans } from "./ScopedBannedPage";

const ban = (accountId: string): ScopedSpaceBan => ({
  accountId,
  banOperationIds: ["a".repeat(64)],
  bannedAtMs: null,
  bannedByAccountId: null,
});
const NAMES: Record<string, string | null> = { a: "Ayşe Demir", b: "Bob", c: null };
const nameOf = (accountId: string) => NAMES[accountId] ?? null;
const BANS = [ban("a"), ban("b"), ban("c")];

describe("filterBans", () => {
  it("keeps everyone for an empty query", () => {
    expect(filterBans(BANS, "  ", nameOf, "en")).toHaveLength(3);
  });

  it("matches a name ignoring case and diacritics", () => {
    expect(filterBans(BANS, "ayse", nameOf, "en").map((b) => b.accountId)).toEqual(["a"]);
    expect(filterBans(BANS, "BO", nameOf, "en").map((b) => b.accountId)).toEqual(["b"]);
  });

  it("never matches a person whose name this device does not know", () => {
    expect(filterBans(BANS, "c", nameOf, "en")).toEqual([]);
  });
});
