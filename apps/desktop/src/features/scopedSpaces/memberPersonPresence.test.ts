import { describe, expect, it } from "vitest";
import { createMemberPersonPresenceProjection } from "./memberPersonPresence";
import type { MemberView } from "./memberSections";
const member = () => ({ accountId: "peer", isLocal: false, presence: "online", lastSeenMs: null, path: "direct", rttMs: 12 }) as MemberView;
describe("member facts stay aligned", () => {
  it("hidden suppresses online grouping, dot state, last seen and path with stable unchanged references", () => {
    const project = createMemberPersonPresenceProjection(), original = member();
    const hidden = () => ({ state: "offline" as const, hidden: true, lastSeenMs: 999 });
    const first = project([original], hidden)[0];
    expect(first).toMatchObject({ presence: "offline", lastSeenMs: null, path: null, rttMs: null });
    expect(project([original], hidden)[0]).toBe(first);
  });
  it("a visible relayed heartbeat can be online without a direct path; absent carrier never overrides known scoped evidence", () => {
    const project = createMemberPersonPresenceProjection(), original = { ...member(), presence: "offline" as const, path: null, rttMs: null };
    expect(project([original], () => ({ state: "online", hidden: false, lastSeenMs: null }))[0])
      .toMatchObject({ presence: "online", path: null, lastSeenMs: null });
    expect(project([original], () => null)[0]).toBe(original);
    expect(project([original], () => ({ state: "unknown", hidden: false, lastSeenMs: null }))[0]).toBe(original);
  });
  it("returns the last list while no row changed (R4-D-02)", () => {
    const project = createMemberPersonPresenceProjection(), original = member();
    const first = project([original], () => null);
    expect(project([original], () => null)).toBe(first);
    expect(project([original], () => ({ state: "offline", hidden: true, lastSeenMs: null }))).not.toBe(first);
  });
});
