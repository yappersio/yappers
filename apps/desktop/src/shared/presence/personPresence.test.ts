import { describe, expect, it } from "vitest";
import { personPresenceLabel, shortLastSeen, type PersonPresence } from "./personPresence";
const en = { online: "Online", offline: "Offline", lastSeen: (ago: string) => `Last seen ${ago}`, lastSeenNow: "Last seen just now" };
const tr = { online: "Çevrimiçi", offline: "Çevrimdışı", lastSeen: (ago: string) => `Son görülme ${ago}`, lastSeenNow: "Az önce görüldü" };
const now = 1_800_000_000_000;
describe("one privacy-aware person wording", () => {
  it("shows chosen status only with visible online evidence, independent of a direct link", () => {
    const visible: PersonPresence = { state: "online", hidden: false, lastSeenMs: null };
    expect(personPresenceLabel(visible, "Available", now, "en", en)).toEqual({ label: "Available", dot: "online" });
    expect(personPresenceLabel(visible, "", now, "tr", tr)).toEqual({ label: "Çevrimiçi", dot: "online" });
  });
  it("keeps unknown and missing carrier evidence from exposing a chosen status or presence dot", () => {
    expect(personPresenceLabel(null, "Available", now, "en", en)).toEqual({ label: "Offline", dot: null });
    expect(personPresenceLabel({ state: "unknown", hidden: false, lastSeenMs: now }, "Meşgul", now, "tr", tr))
      .toEqual({ label: "Çevrimdışı", dot: null });
  });
  it("a hidden tombstone clears even conflicting online and known-contact fallback evidence", () => {
    for (const state of ["online", "offline"] as const) {
      expect(personPresenceLabel({ state, hidden: true, lastSeenMs: now - 60_000 }, "Available", now, "en", en))
        .toEqual({ label: "Offline", dot: "offline" });
    }
  });
  it("uses the same Offline plus Last seen wording in EN/TR, retaining no user status while offline", () => {
    const offline: PersonPresence = { state: "offline", hidden: false, lastSeenMs: now - 3 * 24 * 3_600_000 };
    expect(personPresenceLabel(offline, "Available", now, "en", en).label).toBe("Offline · Last seen 3 days ago");
    expect(personPresenceLabel(offline, "Available", now, "tr", tr).label).toBe("Çevrimdışı · Son görülme 3 gün önce");
  });
  it("does not render malformed observation timestamps and keeps current-device clock reversal wording bounded", () => {
    const value: PersonPresence = { state: "offline", hidden: false, lastSeenMs: Number.NaN };
    expect(personPresenceLabel(value, null, now, "en", en).label).toBe("Offline");
    expect(personPresenceLabel({ ...value, lastSeenMs: now + 5_000 }, null, now, "en", en).label)
      .toBe("Offline · Last seen just now");
  });
});
describe("the short last seen of an offline list row", () => {
  it("is a short relative time, now under a minute, and nothing without a time", () => {
    expect(shortLastSeen(now, now - 30_000, "en", "now")).toBe("now");
    expect(shortLastSeen(now, now - 2 * 3_600_000, "en", "now")).toBe(
      new Intl.RelativeTimeFormat("en", { numeric: "always", style: "narrow" }).format(-2, "hour"));
    expect(shortLastSeen(now, now - 3 * 86_400_000, "tr", "şimdi")).toBe(
      new Intl.RelativeTimeFormat("tr", { numeric: "always", style: "narrow" }).format(-3, "day"));
    expect(shortLastSeen(now, null, "en", "now")).toBeNull();
    expect(shortLastSeen(now, -1, "en", "now")).toBeNull();
  });
});
