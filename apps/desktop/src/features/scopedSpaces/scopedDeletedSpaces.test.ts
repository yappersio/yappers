import { beforeEach, describe, expect, it, vi } from "vitest";

import { scopedListSpaces, type ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";

import {
  liveScopedSpaces,
  resetDeletedScopedSpaces,
  subscribeDeletedScopedSpaces,
  takeDeletedScopedSpaces,
  wasScopedSpaceDeleted,
} from "./scopedDeletedSpaces";
import { fetchScopedSpaceList } from "./scopedSpaceQueries";
import { SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

vi.mock("../../bridge/scopedSpacesBridge", () => ({
  scopedListSpaces: vi.fn(),
  scopedSpaceChannels: vi.fn(),
  scopedSpaceMembersPage: vi.fn(),
}));

const ACCOUNT = "1".repeat(64);
const OTHER_ACCOUNT = "2".repeat(64);
const LIVE = "a".repeat(64);
const GONE = "b".repeat(64);
const ALSO_GONE = "c".repeat(64);

function space(spaceId: string, name: string, overrides: Partial<ScopedSpaceSummary> = {}): ScopedSpaceSummary {
  return {
    spaceId,
    name,
    ownerAccountId: "9".repeat(64),
    isOwner: false,
    isMember: true,
    permissions: ["view_channel"],
    isAdmin: false,
    channelCount: 1,
    avatar: null,
    archived: false,
    updateRequired: false,
    ...overrides,
  };
}

beforeEach(() => {
  resetDeletedScopedSpaces();
  vi.mocked(scopedListSpaces).mockReset();
});

describe("liveScopedSpaces", () => {
  it("keeps the live Spaces and queues each one their owner deleted, remembering it", () => {
    const woken = vi.fn();
    subscribeDeletedScopedSpaces(woken);

    const live = liveScopedSpaces(ACCOUNT, [
      space(LIVE, "Design"),
      space(GONE, "Film Club", { archived: true, updateRequired: false }),
    ]);

    expect(live.map((entry) => entry.spaceId)).toEqual([LIVE]);
    expect(wasScopedSpaceDeleted(GONE)).toBe(true);
    expect(wasScopedSpaceDeleted(LIVE)).toBe(false);
    expect(woken).toHaveBeenCalledTimes(1);
    expect(takeDeletedScopedSpaces(ACCOUNT)).toEqual([
      { accountId: ACCOUNT, spaceId: GONE, name: "Film Club" },
    ]);
  });

  it("wakes nobody while nothing was deleted", () => {
    const woken = vi.fn();
    subscribeDeletedScopedSpaces(woken);
    liveScopedSpaces(ACCOUNT, [space(LIVE, "Design")]);
    expect(woken).not.toHaveBeenCalled();
    expect(takeDeletedScopedSpaces(ACCOUNT)).toEqual([]);
  });

  it("queues a Space once however often the list shows it, and hands it over once", () => {
    liveScopedSpaces(ACCOUNT, [space(GONE, "Film Club", { archived: true, updateRequired: false })]);
    liveScopedSpaces(ACCOUNT, [space(GONE, "Film Club", { archived: true, updateRequired: false })]);
    expect(takeDeletedScopedSpaces(ACCOUNT)).toHaveLength(1);
    expect(takeDeletedScopedSpaces(ACCOUNT)).toEqual([]);
  });

  it("hands each account only its own, and drops what belongs to another", () => {
    liveScopedSpaces(ACCOUNT, [space(GONE, "Film Club", { archived: true, updateRequired: false })]);
    liveScopedSpaces(OTHER_ACCOUNT, [space(ALSO_GONE, "Book Club", { archived: true, updateRequired: false })]);
    expect(takeDeletedScopedSpaces(OTHER_ACCOUNT)).toEqual([
      { accountId: OTHER_ACCOUNT, spaceId: ALSO_GONE, name: "Book Club" },
    ]);
    expect(takeDeletedScopedSpaces(ACCOUNT)).toEqual([]);
  });

  it("queues nothing before an account is active, and none for the owner's own Space", () => {
    liveScopedSpaces(null, [space(GONE, "Film Club", { archived: true, updateRequired: false })]);
    liveScopedSpaces(ACCOUNT, [space(ALSO_GONE, "Book Club", { archived: true, updateRequired: false, isOwner: true })]);
    expect(takeDeletedScopedSpaces(ACCOUNT)).toEqual([]);
    // Both are still known as deleted, for the departure notice.
    expect(wasScopedSpaceDeleted(GONE)).toBe(true);
    expect(wasScopedSpaceDeleted(ALSO_GONE)).toBe(true);
  });

  it("stops waking a listener that unsubscribed", () => {
    const woken = vi.fn();
    const stop = subscribeDeletedScopedSpaces(woken);
    stop();
    liveScopedSpaces(ACCOUNT, [space(GONE, "Film Club", { archived: true, updateRequired: false })]);
    expect(woken).not.toHaveBeenCalled();
  });
});

describe("fetchScopedSpaceList with a deleted Space", () => {
  it("never puts the deleted Space in the list, and queues it for the active account", async () => {
    const store = createScopedSpaceQueryStore();
    store.getState().activateAccount(ACCOUNT);
    vi.mocked(scopedListSpaces).mockResolvedValue({
      spaces: [space(LIVE, "Design"), space(GONE, "Film Club", { archived: true, updateRequired: false })],
      syncing: [],
    });

    await fetchScopedSpaceList(store);

    const entry = store.getState().entries[SCOPED_SPACE_LIST_KEY];
    expect(entry).toMatchObject({ kind: "spaceList", status: "ready" });
    expect(entry?.kind === "spaceList" ? entry.spaces.map((s) => s.spaceId) : null).toEqual([LIVE]);
    expect(takeDeletedScopedSpaces(ACCOUNT).map((entry) => entry.spaceId)).toEqual([GONE]);
  });
});
