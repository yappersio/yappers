import { describe, expect, it } from "vitest";
import { createMemberPersonPresenceProjection } from "./memberPersonPresence";
import type { MemberView } from "./memberSections";
const member = () => ({ accountId: "peer", isLocal: false, presence: "online", lastSeenMs: null, path: "direct", rttMs: 12 }) as MemberView;
describe("member facts stay aligned", () => {
  it("hidden suppresses online grouping, dot state, last seen and path with stable unchanged references", () => {
    const project = createMemberPersonPresenceProjection(), original = member();
    const hidden = () => ({ state: "offline" as const, hidden: true, lastSeenMs: 999 });
    const first = project([original], new Map([["peer", hidden()]]))[0];
    expect(first).toMatchObject({ presence: "offline", lastSeenMs: null, path: null, rttMs: null });
    expect(project([original], new Map([["peer", hidden()]]))[0]).toBe(first);
  });
  it("a visible relayed heartbeat can be online without a direct path; absent carrier never overrides known scoped evidence", () => {
    const project = createMemberPersonPresenceProjection(), original = { ...member(), presence: "offline" as const, path: null, rttMs: null };
    expect(project([original], new Map([["peer", { state: "online", hidden: false, lastSeenMs: null }]]))[0])
      .toMatchObject({ presence: "online", path: null, lastSeenMs: null });
    expect(project([original], new Map())[0]).toBe(original);
    expect(project([original], new Map([["peer", { state: "unknown", hidden: false, lastSeenMs: null }]]))[0]).toBe(original);
  });
  it("returns the last list while no row changed (R4-D-02)", () => {
    const project = createMemberPersonPresenceProjection(), original = member();
    const first = project([original], new Map());
    expect(project([original], new Map())).toBe(first);
    expect(project([original], new Map([["peer", { state: "offline", hidden: true, lastSeenMs: null }]]))).not.toBe(first);
  });
});

it("only projects changed accounts among 5,000 loaded members", () => {
  let reads = 0;
  const views = Array.from({ length: 5_000 }, (_, i) => ({ ...member(), accountId: String(i),
    get isLocal() { reads++; return false; },
  }));
  const project = createMemberPersonPresenceProjection();
  const before = project(views, new Map());
  reads = 0;
  const hidden = { state: "offline" as const, hidden: true, lastSeenMs: null };
  const after = project(views, new Map([["123", hidden]]));
  expect(reads).toBe(2);
  expect(after[123]?.presence).toBe("offline");
  expect(after[122]).toBe(before[122]);
  expect(project(views, new Map([["123", { ...hidden }]]))).toBe(after);
  expect(reads).toBe(2);
  expect(project(views, new Map())[123]).toBe(views[123]);
});
