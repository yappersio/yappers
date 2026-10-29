import { beforeEach, expect, it, vi } from "vitest";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { scopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import {
  SCOPED_SPACE_LIST_KEY,
  scopedMembersKey,
} from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { createInboxSpaceSources } from "./inboxSpaceSources";
import { ME, SPACE, spaceSummary } from "./notificationFixtures";

const ready = { status: "ready", requestGeneration: 1, errorCode: null } as const;
beforeEach(() => {
  scopedSpaceQueryStore.getState().reset();
  scopedSpaceQueryStore.getState().activateAccount(ME);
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

it("after an archive and unarchive, the next own role change is still news", () => {
  const emit = vi.fn();
  const source = createInboxSpaceSources({
    accountId: ME, startedAt: Date.now(), active: () => true,
    changed: new WeakSet(), schedule: vi.fn(), emit,
    allowed: () => true, spaceName: () => "Atlas",
  }, () => ({ names: new Map(), friends: new Set() }), {}, vi.fn());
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
