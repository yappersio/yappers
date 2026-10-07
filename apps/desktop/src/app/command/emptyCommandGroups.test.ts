import { describe, expect, it } from "vitest";

import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import type { ScopedSpaceDashboard } from "../../bridge/scopedSpacesDashboardBridge";
import { commandSpaceSuggestionOrder, emptyCommandGroups } from "./emptyCommandGroups";
import type { CommandGroup, CommandIntent, CommandRecent, CommandResult } from "./types";

function space(spaceId: string, overrides: Partial<ScopedSpaceSummary> = {}): ScopedSpaceSummary {
  return { spaceId, name: spaceId, ownerAccountId: null, isOwner: false, isMember: true,
    permissions: [], isAdmin: false, channelCount: 0, avatar: null, archived: false, updateRequired: false, ...overrides };
}
function dashboard(spaceId: string, lastActivityMs: number | null): ScopedSpaceDashboard {
  return { spaceId, lastActivityMs, memberCount: 1, onlineCount: null, unreadCount: 0,
    mentionCount: 0, mentionsPartial: false, channels: [] };
}
function result(id: string, group: CommandGroup, intent: CommandIntent): CommandResult {
  return { id, group, intent, title: id, subtitle: null, keywords: [], icon: "space",
    sourceRevision: 7, safeRecentDestination: true };
}
function spaceResult(spaceId: string): CommandResult {
  return result(`space:${spaceId}`, "spaces", { kind: "open-space", spaceId });
}
function recent(destinationId: string): CommandRecent { return { destinationId, usedAtMs: 10 }; }
function ids(groups: ReturnType<typeof emptyCommandGroups>): string[] {
  return groups.flatMap(([, rows]) => rows.map((row) => row.id));
}

describe("empty command suggestions", () => {
  it("uses activity, Dock, locale name and stable id ties while keeping missing facts unknown", () => {
    const base = [space("newest"), space("dock"), space("z", { name: "Alpha" }),
      space("a", { name: "Alpha" }), space("last", { name: "Zulu" }), space("zero"), space("unknown")];
    const facts = [dashboard("newest", 20), ...["dock", "z", "a", "last"].map((id) => dashboard(id, 10)),
      dashboard("zero", 0), dashboard("unknown", null)];
    const before = JSON.stringify({ base, facts });
    expect(commandSpaceSuggestionOrder(base, facts, ["dock"], "en-US"))
      .toEqual(["newest", "dock", "a", "z", "last", "zero", "unknown"]);
    expect(JSON.stringify({ base, facts })).toBe(before);
    expect(commandSpaceSuggestionOrder([space("dotless", { name: "I" }), space("dotted", { name: "İ" })], [], [], "tr-TR"))
      .toEqual(["dotless", "dotted"]);
  });

  it("cannot resurrect archived, nonmember or dashboard-only identities, and retains partial facts", () => {
    const partial = { ...dashboard("partial", 30), mentionsPartial: true };
    expect(commandSpaceSuggestionOrder([space("archived", { archived: true, updateRequired: false }), space("left", { isMember: false }),
      space("missing"), space("partial")], [dashboard("archived", 100), dashboard("left", 90),
      dashboard("dashboard-only", 80), partial], [], "en-US")).toEqual(["partial", "missing"]);
    expect(ids(emptyCommandGroups([spaceResult("missing")], ["dashboard-only", "partial", "missing"], [])))
      .toEqual(["space:missing"]);
  });

  it("fills five dashboard suggestions after skipping recent identities and shows each once", () => {
    const registry = [result("place:home", "places", { kind: "navigate", route: { kind: "home" } }),
      ...["a", "b", "c", "d", "e", "f", "g", "h"].map(spaceResult)];
    const groups = emptyCommandGroups(registry, ["a", "b", "c", "d", "e", "f", "g", "h"], [recent("space:a")]);
    expect(groups[0]?.[0]).toBe("spaces");
    expect(groups[0]?.[1].map((row) => row.id))
      .toEqual(["space:b", "space:c", "space:d", "space:e", "space:f"]);
    expect(groups[1]?.[0]).toBe("recents");
    expect(groups[1]?.[1].map((row) => row.id)).toEqual(["space:a"]);
    expect(ids(groups))
      .toEqual(["space:b", "space:c", "space:d", "space:e", "space:f", "space:a", "place:home"]);
    expect(groups[0]?.[1][0]).toBe(registry[2]);
    expect(registry[2]?.intent).toEqual({ kind: "open-space", spaceId: "b" });
  });

  it("fills past missing rows and duplicate Space ids without exceeding five suggestions", () => {
    const registry = ["a", "b", "c", "d", "e", "f"].map(spaceResult);
    const groups = emptyCommandGroups(
      registry,
      ["missing", "a", "a", "b", "c", "d", "e", "f"],
      [recent("space:a")],
    );
    expect(groups[0]?.[1].map((row) => row.id))
      .toEqual(["space:b", "space:c", "space:d", "space:e", "space:f"]);
    expect(groups[1]?.[1].map((row) => row.id)).toEqual(["space:a"]);
  });

  it("holds text and voice channel destinations until a query, including a recorded channel recent", () => {
    const registry = [result("channel:s:text", "channels", { kind: "open-channel", spaceId: "s", channelId: "text" }),
      result("voice:join:s:v", "actions", { kind: "join-voice", spaceId: "s", channelId: "v" }),
      result("voice:leave", "actions", { kind: "leave-voice" }),
      result("voice:mute", "actions", { kind: "toggle-mute" }), spaceResult("s")];
    expect(ids(emptyCommandGroups(registry, ["s"], [recent("channel:s:text")])))
      .toEqual(["space:s", "voice:leave", "voice:mute"]);
  });

  it("preserves other recent destinations, current action rows and the existing total bound", () => {
    const places = Array.from({ length: 40 }, (_, i) => result(`place:${i}`, "places", { kind: "navigate", route: { kind: "home" } }));
    const person = result("person:accepted", "people", { kind: "open-person", accountId: "accepted" });
    const source = [...["a", "b", "c", "d", "e", "f"].map(spaceResult), person, ...places];
    const groups = emptyCommandGroups(source, ["a", "b", "c", "d", "e", "f"], [recent(person.id)]);
    expect(ids(groups)).toHaveLength(30);
    expect(ids(groups).slice(0, 5)).toEqual(["space:a", "space:b", "space:c", "space:d", "space:e"]);
    expect(ids(groups)).toContain(person.id);
    expect(ids(groups)).not.toContain("space:f");
    expect(source).toHaveLength(47);
  });

  it("deduplicates identities and removes stale account recents without inventing a result", () => {
    const row = spaceResult("only");
    const conflicting = { ...spaceResult("other"), id: row.id };
    const archived = spaceResult("archived");
    const unsafe = { ...result("activity:provider:1", "activity", { kind: "open-activity", deliveryId: null }),
      safeRecentDestination: false };
    const groups = emptyCommandGroups([row, conflicting, archived, unsafe], ["only", "other", "only"],
      [recent("space:old-account"), recent(archived.id), recent(unsafe.id)]);
    expect(ids(groups)).toEqual(["space:only"]);
    expect(groups[0]?.[1][0]).toBe(row);
    expect(emptyCommandGroups([{ ...row, safeRecentDestination: false }, row], ["only"], [])).toEqual([]);
    expect(emptyCommandGroups([], ["only"], [recent("space:only")])).toEqual([]);
  });
});
