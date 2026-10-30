import { beforeEach, expect, it, vi } from "vitest";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { scopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import {
  SCOPED_SPACE_LIST_KEY,
  scopedChannelsKey,
  scopedMembersKey,
} from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { createInboxSpaceSources } from "./inboxSpaceSources";
import { createHarness } from "./notificationHarness";
import {
  GENERAL,
  ME,
  SPACE,
  channelSummary,
  scopedMessage,
  spaceSummary,
} from "./notificationFixtures";

const io = vi.hoisted(() => ({ marker: vi.fn(), pages: vi.fn() }));
vi.mock("../../bridge/scopedMessagesBridge", async (original) => ({
  ...(await original<typeof import("../../bridge/scopedMessagesBridge")>()),
  scopedChannelReadMarker: io.marker,
  scopedChannelMessages: io.pages,
}));

const ready = { status: "ready", requestGeneration: 1, errorCode: null } as const;
beforeEach(() => {
  scopedSpaceQueryStore.getState().reset();
  scopedSpaceQueryStore.getState().activateAccount(ME);
  vi.clearAllMocks();
});
function archive(archived: boolean) {
  scopedSpaceQueryStore.getState().replace(SCOPED_SPACE_LIST_KEY, {
    ...ready, kind: "spaceList", syncing: [], spaces: [spaceSummary({ archived })],
  });
}
function roles(roleIds: string[]) {
  const own = { accountId: ME, isOwner: false, isAdmin: false, roleIds, displayName: "Me" };
  scopedSpaceQueryStore.getState().replace(scopedMembersKey(SPACE), {
    ...ready, kind: "members", spaceId: SPACE, members: [own as ScopedSpaceMember],
  });
}
function sources(emit = vi.fn()) {
  return createInboxSpaceSources({
    accountId: ME, startedAt: Date.now(), active: () => true,
    changed: new WeakSet(), schedule: vi.fn(), emit,
    allowed: () => true, spaceName: () => "Atlas",
  }, () => ({ names: new Map(), friends: new Set() }), {}, vi.fn());
}

it("after an archive and unarchive, the next own role change is still news", () => {
  const emit = vi.fn();
  const source = sources(emit);
  archive(false);
  roles(["member"]);
  source.read(Date.now());
  archive(true);
  source.read(Date.now());
  // Only the Space list changes: the same cached members entry comes back.
  archive(false);
  source.read(Date.now());
  roles(["moderator"]);
  source.read(Date.now());
  expect(emit.mock.calls.filter(([event]) => event.kind === "roleChanged")).toHaveLength(1);
  source.stop();
});

it("a catch-up whose Space is archived during its page read emits nothing", async () => {
  const load = createHarness().canonical.getState().loadState;
  if (load.kind !== "ready") throw new Error("missing fixture");
  canonicalStore.getState().acceptSnapshot(load.snapshot);
  let finish!: (page: { messages: ScopedMessage[] }) => void;
  io.marker.mockResolvedValue(null);
  io.pages.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
  const emit = vi.fn();
  const source = sources(emit);
  archive(false);
  scopedSpaceQueryStore.getState().replace(scopedChannelsKey(SPACE), {
    ...ready, kind: "channels", spaceId: SPACE, categories: [],
    channels: [channelSummary({ channelId: GENERAL, unreadCount: 1 })],
  });
  source.read(Date.now());
  await vi.waitFor(() => expect(io.pages).toHaveBeenCalledOnce());
  archive(true);
  finish({ messages: [scopedMessage({ roleMention: true })] });
  await new Promise((resolve) => setTimeout(resolve, 0));
  expect(emit).not.toHaveBeenCalled();
  source.stop();
});
