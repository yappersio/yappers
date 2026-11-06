import { describe, expect, it } from "vitest";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { groupStack, memberNamesLabel } from "./groupMembers";

const member = (n: number, displayName: string | null, isLocal = false) => ({
  accountId: n.toString(16).padStart(64, "0"), isOwner: false, isLocal, displayName,
  membershipOperationId: n.toString(16).padStart(64, "1"), isAdmin: false, roleIds: [],
}) as unknown as ScopedSpaceMember;
const byName = (m: ScopedSpaceMember) => m.displayName;

describe("group member fallbacks", () => {
  it("names an unnamed group by its other members, cut to 20 characters with an ellipsis", () => {
    expect(memberNamesLabel([member(1, "Me", true), member(2, "Aiko"), member(3, "Mert")], byName)).toBe("Aiko, Mert");
    const long = memberNamesLabel([member(2, "Aiko Tanaka"), member(3, "Mert Kaya"), member(4, "Sofia")], byName)!;
    expect(long).toBe("Aiko Tanaka, Mert K\u2026");
    expect([...long]).toHaveLength(20);
  });
  it("leaves out members without a known name and never falls back to an id", () => {
    expect(memberNamesLabel([member(2, null), member(3, " "), member(4, "Elif")], byName)).toBe("Elif");
    expect(memberNamesLabel([member(1, "Me", true), member(2, null)], byName)).toBeNull();
  });
  it("stacks up to three avatars, others first, or two and a +N slot", () => {
    const me = member(1, "Me", true), a = member(2, "A"), b = member(3, "B"), c = member(4, "C");
    const named = () => true;
    expect(groupStack([me, a], 2, named)).toEqual({ members: [a, me], more: 0 });
    expect(groupStack([me, a, b], 3, named)).toEqual({ members: [a, b, me], more: 0 });
    expect(groupStack([me, a, b, c], 7, named)).toEqual({ members: [a, b], more: 5 });
    expect(groupStack([a], 3, named)).toEqual({ members: [a], more: 2 });
  });
  it("puts members with a known name before the nameless ones", () => {
    const me = member(1, "Me", true), nameless = member(2, null), a = member(3, "A"), b = member(4, "B");
    expect(groupStack([me, nameless, a, b], 4, m => m.displayName !== null)).toEqual({ members: [a, b], more: 2 });
  });
});
