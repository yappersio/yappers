import { describe, expect, it } from "vitest";
import type { ContactSnapshot } from "../../bridge/backend";
import type { GroupPreviewMember } from "../../bridge/groupsBridge";
import { contactNamer, groupLabel, groupStack, memberNamesLabel } from "./groupMembers";

const id = (n: number) => n.toString(16).padStart(64, "0");
const member = (n: number, displayName: string | null): GroupPreviewMember => ({ accountId: id(n), displayName });
const byName = (m: GroupPreviewMember) => m.displayName;
const me = { accountId: id(1), name: "Me" };

describe("group member fallbacks", () => {
  it("names an unnamed group by its other members, cut to 20 characters with an ellipsis", () => {
    expect(memberNamesLabel([member(2, "Aiko"), member(3, "Mert")], byName)).toBe("Aiko, Mert");
    const long = memberNamesLabel([member(2, "Aiko Tanaka"), member(3, "Mert Kaya"), member(4, "Sofia")], byName)!;
    expect(long).toBe("Aiko Tanaka, Mert K…");
    expect([...long]).toHaveLength(20);
  });
  it("leaves out members without a known name and never falls back to an id", () => {
    expect(memberNamesLabel([member(2, null), member(3, " "), member(4, "Elif")], byName)).toBe("Elif");
    expect(memberNamesLabel([member(2, null)], byName)).toBeNull();
  });
  it("stacks up to three avatars, others first, or two and a +N slot", () => {
    const a = member(2, "A"), b = member(3, "B"), c = member(4, "C");
    const slot = (m: GroupPreviewMember) => ({ accountId: m.accountId, name: m.displayName });
    expect(groupStack([a], 2, me, byName)).toEqual({ members: [slot(a), me], more: 0 });
    expect(groupStack([a, b], 3, me, byName)).toEqual({ members: [slot(a), slot(b), me], more: 0 });
    expect(groupStack([a, b, c], 7, me, byName)).toEqual({ members: [slot(a), slot(b)], more: 5 });
    expect(groupStack([a], 3, me, byName)).toEqual({ members: [slot(a), me], more: 1 });
  });
  it("puts members with a known name before the nameless ones, and gives the nameless a seed only", () => {
    const nameless = member(2, null), a = member(3, "A");
    expect(groupStack([nameless, a], 3, me, byName).members).toEqual([{ accountId: id(3), name: "A" }, { accountId: id(2), name: null }, me]);
  });
});

describe("the name a group shows everywhere", () => {
  const contacts = [{ accountId: id(2), state: "accepted", profile: { displayName: "Aiko (friend)" } },
    { accountId: id(5), state: "accepted", profile: null }] as unknown as ContactSnapshot[];
  const nameOf = contactNamer(contacts);
  it("keeps a typed name as typed", () => {
    expect(groupLabel({ name: "Tokyo", previewMembers: [member(2, "Aiko")] }, nameOf, "Group chat")).toBe("Tokyo");
  });
  it("names an unnamed group by its members, the reader's own names first", () => {
    expect(groupLabel({ name: "", previewMembers: [member(2, "Aiko"), member(3, "Mert")] }, nameOf, "Group chat")).toBe("Aiko (friend), Mert");
  });
  it("falls back to the held profile name for a friend without one, and skips the unknown", () => {
    expect(groupLabel({ name: "", previewMembers: [member(5, "Sofia"), member(6, null)] }, nameOf, "Group chat")).toBe("Sofia");
  });
  it("says Group chat when no member name is known, never an id", () => {
    const label = groupLabel({ name: "", previewMembers: [member(6, null), member(7, null)] }, nameOf, "Grup sohbeti");
    expect(label).toBe("Grup sohbeti");
    expect(groupLabel({ name: "", previewMembers: [] }, nameOf, "Group chat")).toBe("Group chat");
  });
});
