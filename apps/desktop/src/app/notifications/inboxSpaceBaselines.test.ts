import { expect, it } from "vitest";
import type { ScopedQueryEntry } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { SCOPED_SPACE_LIST_KEY } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { channelSummary, spaceSummary } from "./notificationFixtures";
import { pruneInboxSpaceBaselines } from "./inboxSpaceBaselines";

const ready = { status: "ready", requestGeneration: 1, errorCode: null } as const;
function fixture() {
  const baselines = {
    ownNames: new Map([["s", "Alice"]]),
    rolesSeen: new Map([["s", "admin"]]),
    voiceSeen: new Map([["s/v", new Set(["Bob:device:session"])]]),
    cursors: { "s/t": "cursor" } as Record<string, string | null>,
  };
  const query: { accountId: string; entries: Record<string, ScopedQueryEntry> } = {
    accountId: "me", entries: {
    members: { ...ready, kind: "members", spaceId: "s", members: [] },
    voice: { ...ready, kind: "voiceParticipants", spaceId: "s", channelId: "v", participants: [] },
    channels: { ...ready, kind: "channels", spaceId: "s", categories: [], channels: [
      channelSummary({ channelId: "t" }),
      channelSummary({ channelId: "v", channelType: "voice" }),
    ] },
    messages: {
      ...ready, kind: "messages", spaceId: "s", channelId: "t", messages: [], nextCursor: null,
    },
  } };
  const sizes = () => [baselines.ownNames.size, baselines.rolesSeen.size,
    baselines.voiceSeen.size, Object.keys(baselines.cursors).length];
  return { baselines, query, sizes };
}

it("releases each baseline with its cached source while retaining other live sources", () => {
  const { baselines, query, sizes } = fixture();
  pruneInboxSpaceBaselines(query, "me", baselines);
  expect(sizes()).toEqual([1, 1, 1, 1]);
  delete query.entries.members;
  pruneInboxSpaceBaselines(query, "me", baselines);
  expect(sizes()).toEqual([0, 0, 1, 1]);
  delete query.entries.voice;
  delete query.entries.messages;
  delete query.entries.channels;
  pruneInboxSpaceBaselines(query, "me", baselines);
  expect(sizes()).toEqual([0, 0, 0, 0]);
});

it.each(["left", "archived", "absent"])("releases a %s Space despite stale cached entries", (state) => {
  const { baselines, query, sizes } = fixture();
  query.entries[SCOPED_SPACE_LIST_KEY] = { ...ready, kind: "spaceList", syncing: [],
    spaces: state === "absent" ? [] : [spaceSummary({
      spaceId: "s", isMember: state !== "left", archived: state === "archived",
    })],
  };
  const { entries } = pruneInboxSpaceBaselines(query, "me", baselines);
  expect(entries.map((entry) => entry.kind)).toEqual(["spaceList"]);
  expect(sizes()).toEqual([0, 0, 0, 0]);
});

it("releases deleted or hidden channels even while their old pages remain cached", () => {
  const { baselines, query, sizes } = fixture();
  query.entries.channels = { ...ready, kind: "channels", spaceId: "s", categories: [], channels: [] };
  const { entries, channels } = pruneInboxSpaceBaselines(query, "me", baselines);
  expect(entries.map((entry) => entry.kind)).toEqual(["members", "channels"]);
  expect(channels.size).toBe(0);
  expect(sizes()).toEqual([1, 1, 0, 0]);
});

it("releases every baseline on query eviction and account switch", () => {
  for (const change of ["eviction", "account"] as const) {
    const { baselines, query, sizes } = fixture();
    if (change === "eviction") query.entries = {};
    else query.accountId = "other";
    expect(pruneInboxSpaceBaselines(query, "me", baselines).entries).toEqual([]);
    expect(sizes()).toEqual([0, 0, 0, 0]);
  }
});
