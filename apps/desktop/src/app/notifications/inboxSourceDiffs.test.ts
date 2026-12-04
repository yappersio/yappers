import { expect, it } from "vitest";
import * as diff from "./inboxSourceDiffs";
const source = <T>(value: unknown) => value as T;
const names = new Map([["a", "Aiko"]]);
it("contact transitions recover pending and closed-app accepted requests", () => {
  const pending = [{ accountId: "a", state: "pending" as const, canAccept: true, requestId: "r" }];
  expect(diff.diffContactRequests(null, pending, [], names, 1)[0].kind).toBe("friendRequest");
  expect(diff.diffContactRequests(pending, [], [], names, 2)).toEqual([]);
  const [accepted] = diff.diffContactRequests(
    null,
    [{ ...pending[0], state: "accepted" }],
    [{ peer: "a", requestId: "r" }],
    names,
    3,
  );
  expect(accepted.kind).toBe("friendAccepted");
  expect(accepted.ext.actorId).toBe("a");
});
it("devices baseline quietly and detect add, revocation and removal", () => {
  type Devices = Parameters<typeof diff.diffDevices>[1];
  const devices = source<Devices>([
    {
      deviceId: "d",
      deviceGeneration: 1,
      isLocal: false,
      status: "active",
      name: "Laptop",
      platform: null,
    },
  ]);
  expect(diff.diffDevices(null, devices, 1)).toEqual([]);
  expect(diff.diffDevices([], devices, 1)[0].kind).toBe("deviceAdded");
  expect(diff.diffDevices(devices, [{ ...devices[0], status: "revoked" }], 2)[0].kind).toBe(
    "deviceRemoved",
  );
  expect(diff.diffDevices(devices, [], 3)[0].kind).toBe("deviceRemoved");
});
it("Space access and own-role diffs report changes only after baseline", () => {
  type Spaces = Parameters<typeof diff.diffSpaceAccess>[1];
  const spaces = source<Spaces>([
    {
      spaceId: "s",
      name: "Tokyo",
      isMember: true,
      isOwner: false,
      isAdmin: false,
      permissions: [],
    },
  ]);
  expect(diff.diffSpaceAccess(null, spaces, 1)).toEqual([]);
  expect(diff.diffSpaceAccess(spaces, [], 2)[0].kind).toBe("spaceRemoved");
  expect(diff.diffSpaceAccess(spaces, [{ ...spaces[0], isAdmin: true }], 2)[0].kind).toBe(
    "roleChanged",
  );
  expect(diff.diffOwnRole(undefined, "admin", "s", "Tokyo", 1)).toEqual([]);
  expect(diff.diffOwnRole("member", "admin", "s", "Tokyo", 2)).toHaveLength(1);
});
it("join identities include their request time and never expose an unknown peer hash as a name", () => {
  const requests = source<Parameters<typeof diff.diffJoinRequests>[0]>([
    { requesterAccountId: "hex-peer", requestedAtMs: 4, displayName: null },
  ]);
  const row = diff.diffJoinRequests(requests, "s", "Tokyo", names, 9)[0];
  expect(row.actor).toBe("");
  expect(row.id).toContain(":4");
  expect(diff.diffJoinRequests([], "s", "Tokyo", names, 10)).toEqual([]);
});
it("file transitions omit names and ignore cancellations, small files and initial pages", () => {
  const run = (before: string | undefined, after: string, bytes = 20 * 1024 * 1024) =>
    diff.diffDownload(before, after, bytes, "file-id", "/settings/contribution", 9);
  expect(run(undefined, "available")).toEqual([]);
  expect(run("waiting", "cancelled")).toEqual([]);
  expect(run("waiting", "available", 1)).toEqual([]);
  expect(run("waiting", "available")[0].context).toBe("");
  expect(run("waiting", "failed")[0].kind).toBe("downloadFailed");
});
it("voice and share diffs notify only new friends after the baseline", () => {
  const after = [
    { id: "a:1", peer: "a" },
    { id: "stranger:1", peer: "stranger" },
  ];
  for (const kind of ["voiceActivity", "screenShare"] as const) {
    expect(diff.diffPresence(null, after, new Set(["a"]), names, kind, "", 1)).toEqual([]);
    expect(diff.diffPresence(new Set(), after, new Set(["a"]), names, kind, "", 2)).toHaveLength(1);
    expect(diff.diffPresence(new Set(["a:1"]), after, new Set(["a"]), names, kind, "", 3)).toEqual(
      [],
    );
  }
});
it("overdue backups have quiet startup recovery and audible new overdue episodes", () => {
  expect(diff.diffBackupStale(undefined, true, 1, 9)[0].quiet).toBe(true);
  expect(diff.diffBackupStale(false, true, 1, 9)[0].quiet).toBe(false);
  expect(diff.diffBackupStale(true, true, 1, 10)).toEqual([]);
  expect(diff.diffBackupStale(true, false, 1, 10)).toEqual([]);
  expect(diff.diffBackupStale(false, true, 1, 9)[0].event.source).toMatchObject({ route: "/settings/privacy?tab=security" });
});
it("app status diffs are version/episode keyed and unchanged entries skip work", () => {
  expect(diff.diffRelease(null, "v1", 1)).toHaveLength(1);
  expect(diff.diffRelease("v1", "v1", 2)).toEqual([]);
  expect(diff.diffDegraded(false, true, 1)).toHaveLength(1);
  expect(diff.diffDegraded(true, true, 2)).toEqual([]);
  const seen = new WeakSet(),
    entry = {};
  expect(diff.changedSource(seen, entry)).toBe(true);
  expect(diff.changedSource(seen, entry)).toBe(false);
  expect(diff.changedSource(seen, {})).toBe(true);
});
it("call history deduplicates missed calls and reports only later outgoing return times", () => {
  const calls = source<Parameters<typeof diff.diffCallHistory>[0]>([
    {
      callId: "missed",
      peerAccountId: "a",
      direction: "incoming",
      outcome: "missed",
      startedAtMs: 1,
      endedAtMs: 2,
    },
    {
      callId: "return",
      peerAccountId: "a",
      direction: "outgoing",
      outcome: "ended",
      startedAtMs: 3,
      endedAtMs: 4,
    },
  ]);
  expect(diff.diffCallHistory(calls, new Set(), "Aiko", 9).events).toHaveLength(1);
  expect(diff.diffCallHistory(calls, new Set(["missed"]), "Aiko", 10).events).toEqual([]);
  expect(diff.diffCallHistory(calls, new Set(), "Aiko", 9).returnedAt).toBe(3);
});
it("reaction diffs ignore baseline and own votes", () => {
  const reaction = (count: number, reactedByMe = false) => [{ emoji: "like", count, reactedByMe }];
  expect(diff.diffReactions(undefined, reaction(1), "m", "/people", 1)).toEqual([]);
  expect(diff.diffReactions(reaction(0), reaction(1, true), "m", "/people", 2)).toEqual([]);
  expect(diff.diffReactions(reaction(0), reaction(1), "m", "/people", 3)).toHaveLength(1);
});

it("outgoing acceptance emits in-session once, then stays quiet", () => {
  const pending = [{ accountId: "a", state: "pending" as const, canAccept: false, requestId: "r" }];
  const accepted = [{ ...pending[0], state: "accepted" as const }];
  expect(diff.diffContactRequests(pending, accepted, [], names, 2)[0].kind).toBe("friendAccepted");
  expect(diff.diffContactRequests(accepted, accepted, [], names, 3)).toEqual([]);
});
