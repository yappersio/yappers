import { beforeEach, describe, expect, it, vi } from "vitest";

import type { ScopedMemberPresence, ScopedSpacePresence } from "../../bridge/scopedPresenceBridge";
import type { AppInvalidatedEvent } from "../../bridge/stateEvents";
import {
  refreshWatchedSpacePresence,
  spaceHeaderFacts,
  watchSpacePresence,
  withLocalPresence,
} from "./spacePresence";

const bridge = vi.hoisted(() => ({
  presence: vi.fn<(spaceId: string) => Promise<ScopedSpacePresence>>(),
  handler: null as ((event: AppInvalidatedEvent) => void) | null,
  stop: vi.fn(),
}));

vi.mock("../../bridge/scopedPresenceBridge", () => ({ scopedSpacePresence: bridge.presence }));
vi.mock("../../bridge/stateEvents", () => ({
  listenForInvalidations: (handler: (event: AppInvalidatedEvent) => void) => {
    bridge.handler = handler;
    return Promise.resolve(bridge.stop);
  },
}));

function member(accountId: string, online: boolean, path: "direct" | "relayed" | "unknown" | null) {
  const presence: ScopedMemberPresence = {
    accountId,
    online,
    lastSeenMs: null,
    link: path === null ? null : { path, rttMs: null },
  };
  return presence;
}

function event(accountId: string, spaceIds: string[]): AppInvalidatedEvent {
  return {
    revision: 1,
    accountId,
    sessionId: 1,
    full: false,
    fullCause: null,
    scopes: spaceIds.map((spaceId) => ({ kind: "spacePresence", spaceId })),
  };
}

describe("Space header facts", () => {
  it("counts online members and live sessions by path, and nothing before presence is known", () => {
    expect(spaceHeaderFacts("connecting", null, null)).toEqual({
      syncing: "connecting",
      members: null,
      online: null,
      peers: null,
    });
    const presence: ScopedSpacePresence = {
      members: [
        member("a", true, "direct"),
        member("b", true, "relayed"),
        member("c", true, null),
        member("d", false, null),
        member("e", true, "unknown"),
      ],
      sharing: true,
    };
    expect(spaceHeaderFacts(null, 5, presence)).toEqual({
      syncing: null,
      members: 5,
      online: 4,
      peers: { direct: 1, relayed: 1, unknown: 1 },
    });
  });
});

describe("the local account's own presence", () => {
  it("counts a lone member online while this device runs and shares, with no peer session", () => {
    // The backend's own row for the reader reads offline: only this device's knowledge counts.
    const alone: ScopedSpacePresence = { members: [member("me", false, null)], sharing: true };
    expect(spaceHeaderFacts(null, 1, withLocalPresence(alone, "me"))).toEqual({
      syncing: null,
      members: 1,
      online: 1,
      peers: { direct: 0, relayed: 0, unknown: 0 },
    });
  });

  it("keeps the header's count steady while the reader's network row flips, never 1 here then 2 here", () => {
    for (const own of [false, true, false, true]) {
      const answer: ScopedSpacePresence = {
        members: [member("b", true, "direct"), member("me", own, null)],
        sharing: true,
      };
      expect(spaceHeaderFacts(null, 2, withLocalPresence(answer, "me"))).toMatchObject({
        online: 2,
        peers: { direct: 1, relayed: 0, unknown: 0 },
      });
    }
  });

  it("never counts the reader who hides its status, and never twice", () => {
    const hidden: ScopedSpacePresence = { members: [member("me", true, null)], sharing: false };
    expect(withLocalPresence(hidden, "me")?.members).toEqual([
      { accountId: "me", online: false, lastSeenMs: null, link: null },
    ]);
    const shared: ScopedSpacePresence = {
      members: [member("me", true, "direct"), member("b", true, null)],
      sharing: true,
    };
    expect(spaceHeaderFacts(null, 2, withLocalPresence(shared, "me"))).toMatchObject({
      online: 2,
      peers: { direct: 0, relayed: 0, unknown: 0 },
    });
  });

  it("adds the reader's row when presence left it out, and keeps nothing before the first answer", () => {
    const others: ScopedSpacePresence = { members: [member("b", true, null)], sharing: true };
    expect(withLocalPresence(others, "me")?.members.map((row) => [row.accountId, row.online])).toEqual([
      ["b", true],
      ["me", true],
    ]);
    expect(withLocalPresence(null, "me")).toBeNull();
  });
});

describe("Space presence watches", () => {
  beforeEach(() => {
    bridge.presence.mockReset().mockResolvedValue({ members: [], sharing: true });
    bridge.stop.mockReset();
    bridge.handler = null;
  });

  it("fetches once per Space, refetches on its own invalidation, and stops with the last view", async () => {
    const first = watchSpacePresence("account-a", "tokyo");
    const second = watchSpacePresence("account-a", "tokyo");
    expect(bridge.presence).toHaveBeenCalledTimes(1);
    expect(bridge.handler).not.toBeNull();
    bridge.handler?.(event("account-a", ["istanbul"]));
    bridge.handler?.(event("account-b", ["tokyo"]));
    expect(bridge.presence).toHaveBeenCalledTimes(1);
    bridge.handler?.(event("account-a", ["tokyo"]));
    expect(bridge.presence).toHaveBeenCalledTimes(2);
    first();
    second();
    await Promise.resolve();
    await Promise.resolve();
    expect(bridge.stop).toHaveBeenCalledTimes(1);
  });

  it("fetches every watched Space again on request, with no invalidation to hear", async () => {
    // This device's sharing choice changed with no network running: nothing was published.
    const tokyo = watchSpacePresence("account-a", "tokyo");
    const istanbul = watchSpacePresence("account-a", "istanbul");
    expect(bridge.presence).toHaveBeenCalledTimes(2);
    refreshWatchedSpacePresence();
    expect(bridge.presence).toHaveBeenCalledTimes(4);
    expect(bridge.presence.mock.calls.slice(2).map(([spaceId]) => spaceId)).toEqual([
      "tokyo",
      "istanbul",
    ]);
    tokyo();
    refreshWatchedSpacePresence();
    expect(bridge.presence).toHaveBeenCalledTimes(5);
    istanbul();
    // Nothing on screen, nothing to fetch.
    refreshWatchedSpacePresence();
    expect(bridge.presence).toHaveBeenCalledTimes(5);
    await Promise.resolve();
  });
});
