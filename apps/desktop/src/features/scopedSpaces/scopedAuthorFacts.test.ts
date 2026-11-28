import { describe, expect, it } from "vitest";

import {
  authorFactsFor,
  publishAuthorFacts,
  releaseAuthorFacts,
  type AuthorFacts,
} from "./scopedAuthorFacts";

const SPACE_A = "a".repeat(64);
const SPACE_B = "b".repeat(64);
const ACCOUNT = "c".repeat(64);

function facts(name: string, roleLabel: string | null = null): AuthorFacts {
  return {
    name,
    roleLabel,
    roleIsUserText: false,
    color: undefined,
    badge: null,
    copiedName: null,
    sameNameMember: false,
    bot: false,
  };
}

describe("Space author facts", () => {
  it("keeps the same account's facts apart in two Spaces", () => {
    const a = {};
    const b = {};
    publishAuthorFacts(SPACE_A, a, [[ACCOUNT, facts("A member", "Admin")]]);
    publishAuthorFacts(SPACE_B, b, [[ACCOUNT, facts("B member", "Owner")]]);
    expect(authorFactsFor(SPACE_A, ACCOUNT)?.name).toBe("A member");
    expect(authorFactsFor(SPACE_A, ACCOUNT)?.roleLabel).toBe("Admin");
    expect(authorFactsFor(SPACE_B, ACCOUNT)?.name).toBe("B member");
    expect(authorFactsFor(SPACE_B, ACCOUNT)?.roleLabel).toBe("Owner");
    releaseAuthorFacts(a);
    releaseAuthorFacts(b);
  });

  it("removes only the unmounted timeline's hold", () => {
    const first = {};
    const second = {};
    publishAuthorFacts(SPACE_A, first, [[ACCOUNT, facts("First")]]);
    publishAuthorFacts(SPACE_A, second, [[ACCOUNT, facts("Second")]]);
    expect(authorFactsFor(SPACE_A, ACCOUNT)?.name).toBe("Second");
    releaseAuthorFacts(second);
    expect(authorFactsFor(SPACE_A, ACCOUNT)?.name).toBe("First");
    releaseAuthorFacts(first);
    expect(authorFactsFor(SPACE_A, ACCOUNT)).toBeUndefined();
  });

  it("drops an author the timeline no longer publishes", () => {
    const timeline = {};
    const other = "d".repeat(64);
    publishAuthorFacts(SPACE_A, timeline, [[ACCOUNT, facts("Old")], [other, facts("Other")]]);
    publishAuthorFacts(SPACE_A, timeline, [[other, facts("Other")]]);
    expect(authorFactsFor(SPACE_A, ACCOUNT)).toBeUndefined();
    expect(authorFactsFor(SPACE_A, other)?.name).toBe("Other");
    releaseAuthorFacts(timeline);
  });
});
