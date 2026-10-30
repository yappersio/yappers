import { expect, it } from "vitest";
import type { ScopedQueryEntry } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { SCOPED_SPACE_LIST_KEY } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { channelSummary, spaceSummary } from "./notificationFixtures";
import { pruneInboxSpaceBaselines, readableInboxSpaceSources } from "./inboxSpaceBaselines";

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
  const changed = new WeakSet<object>();
  const prune = () => {
    const readable = readableInboxSpaceSources(query, "me");
    pruneInboxSpaceBaselines(readable, baselines, changed);
    return readable;
  };
  return { baselines, query, sizes, changed, prune };
}
const list = (spaces: ReturnType<typeof spaceSummary>[]): ScopedQueryEntry => ({
  ...ready, kind: "spaceList", syncing: [], spaces,
});

it("releases voice and cursor baselines with their sources; own name and role outlive them", () => {
  const { query, sizes, prune } = fixture();
  prune();
  expect(sizes()).toEqual([1, 1, 1, 1]);
  delete query.entries.members;
  prune();
  expect(sizes()).toEqual([1, 1, 1, 1]);
  delete query.entries.voice;
  delete query.entries.messages;
  delete query.entries.channels;
  prune();
  expect(sizes()).toEqual([1, 1, 0, 0]);
});

it.each(["left", "archived", "absent"])("releases a %s Space despite cached entries", (state) => {
  const { query, sizes, prune } = fixture();
  query.entries[SCOPED_SPACE_LIST_KEY] = list(state === "absent" ? [] : [spaceSummary({
    spaceId: "s", isMember: state !== "left", archived: state === "archived",
  })]);
  expect(prune().entries.map((entry) => entry.kind)).toEqual(["spaceList"]);
  expect(sizes()).toEqual([0, 0, 0, 0]);
});

it("releases deleted or hidden channels even while their old pages remain cached", () => {
  const { query, sizes, prune } = fixture();
  query.entries.channels = {
    ...ready, kind: "channels", spaceId: "s", categories: [], channels: [],
  };
  const { entries, channels } = prune();
  expect(entries.map((entry) => entry.kind)).toEqual(["members", "channels"]);
  expect(channels.size).toBe(0);
  expect(sizes()).toEqual([1, 1, 0, 0]);
});

it("a channel list whose first load failed hides none of the Space's entries", () => {
  const { query, sizes, prune } = fixture();
  query.entries.channels = {
    ...ready, status: "error", errorCode: "x", kind: "channels", spaceId: "s", categories: [],
    channels: [],
  };
  expect(prune().entries.map((entry) => entry.kind)).toEqual([
    "members", "voiceParticipants", "channels", "messages",
  ]);
  expect(sizes()).toEqual([1, 1, 1, 1]);
});

it("an archived Space's members and voice entries are read again when it returns", () => {
  const { query, changed, prune } = fixture();
  const { members, voice } = query.entries;
  if (members.kind !== "members" || voice.kind !== "voiceParticipants") throw new Error("fixture");
  for (const source of [members, members.members, voice, voice.participants]) changed.add(source);
  query.entries[SCOPED_SPACE_LIST_KEY] = list([spaceSummary({ spaceId: "s", archived: true })]);
  prune();
  query.entries[SCOPED_SPACE_LIST_KEY] = list([spaceSummary({ spaceId: "s" })]);
  prune();
  for (const source of [members, members.members, voice, voice.participants]) {
    expect(changed.has(source)).toBe(false);
  }
});

it("releases every baseline on an account switch; eviction keeps own name and role", () => {
  for (const change of ["eviction", "account"] as const) {
    const { query, sizes, prune } = fixture();
    if (change === "eviction") query.entries = {};
    else query.accountId = "other";
    expect(prune().entries).toEqual([]);
    expect(sizes()).toEqual(change === "eviction" ? [1, 1, 0, 0] : [0, 0, 0, 0]);
  }
});
