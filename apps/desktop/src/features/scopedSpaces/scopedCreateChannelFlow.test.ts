import { beforeEach, describe, expect, it, vi } from "vitest";

import type { ScopedChannelGrantee } from "../../bridge/scopedChannelAccessBridge";
import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";

import { moveAndSyncScopedChannelAction, moveScopedChannelAction } from "./scopedCategoryActions";
import {
  attemptCreateChannel,
  channelNameError,
  CREATE_CHANNEL_START,
  createChannelAccess,
  createChannelReducer,
  listedCategoryId,
  scopedChannelTypeOf,
  SCOPED_CHANNEL_KINDS,
  type CreateChannelAction,
  type CreateChannelState,
} from "./scopedCreateChannelFlow";
import { createScopedChannelAction } from "./scopedSpaceActions";
import { scopedChannelsKey } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

vi.mock("./scopedSpaceActions", () => ({ createScopedChannelAction: vi.fn() }));
vi.mock("./scopedCategoryActions", () => ({
  moveScopedChannelAction: vi.fn(),
  moveAndSyncScopedChannelAction: vi.fn(),
}));

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);
const TRIPS = "c".repeat(64);
const FOOD = "d".repeat(64);
const TEXT = enCatalog.scopedSpaces;
const FORM = enCatalog.createForms;
const create = vi.mocked(createScopedChannelAction);
const move = vi.mocked(moveScopedChannelAction);
const sync = vi.mocked(moveAndSyncScopedChannelAction);

const ROLE: ScopedChannelGrantee = { kind: "role", roleId: "5".repeat(64) };
const MEMBER: ScopedChannelGrantee = {
  kind: "member",
  accountId: "3".repeat(64),
  membershipOperationId: "e".repeat(64),
};

function stateAfter(actions: CreateChannelAction[], from: CreateChannelState = CREATE_CHANNEL_START) {
  return actions.reduce(createChannelReducer, from);
}

/** The form with `name` typed and the given choices made. */
function filled(overrides: Partial<CreateChannelState> = {}): CreateChannelState {
  return { ...CREATE_CHANNEL_START, name: "  photo-dump ", ...overrides };
}

function channel(channelId: string, categoryId: string | null): ScopedChannelSummary {
  return {
    channelId,
    name: channelId.slice(0, 4),
    mode: "read_write",
    channelType: "text",
    isPrivate: false,
    unreadCount: 0,
    categoryId,
    topic: null,
    icon: null,
    pinnedCount: 0,
  };
}

beforeEach(() => {
  scopedSpaceQueryStore.getState().reset();
  create.mockReset().mockResolvedValue({ ok: true, channelId: CHANNEL_ID });
  move.mockReset().mockResolvedValue({ ok: true });
  sync.mockReset().mockResolvedValue({ ok: true, synced: true });
});

describe("channelNameError", () => {
  it("asks for a name", () => {
    expect(channelNameError(" ", enCatalog)).toBe(TEXT.channelNameRequired);
    expect(channelNameError("general", enCatalog)).toBeNull();
  });

  it("counts the name in the bytes the wire limits", () => {
    expect(channelNameError("a".repeat(100), enCatalog)).toBeNull();
    expect(channelNameError("a".repeat(101), enCatalog)).toBe(FORM.nameTooLong);
    expect(channelNameError("ş".repeat(50), trCatalog)).toBeNull();
    expect(channelNameError("ş".repeat(51), trCatalog)).toBe(trCatalog.createForms.nameTooLong);
  });
});

describe("listedCategoryId", () => {
  const categories = [{ categoryId: TRIPS, name: "Trips" }];

  it("keeps a category the Space still lists, and none", () => {
    expect(listedCategoryId(categories, TRIPS)).toBe(TRIPS);
    expect(listedCategoryId(categories, null)).toBeNull();
  });

  it("drops a category archived since it was chosen", () => {
    expect(listedCategoryId(categories, FOOD)).toBeNull();
    expect(listedCategoryId([], TRIPS)).toBeNull();
  });
});

describe("the form's steps", () => {
  it("starts every opening with a public text channel, no icon and no category", () => {
    const edited = stateAfter([
      { kind: "name", value: "news" },
      { kind: "type", value: "voice" },
      { kind: "icon", value: "bell" },
      { kind: "category", value: TRIPS },
      { kind: "private", value: true },
    ]);
    expect(edited).toMatchObject({
      name: "news",
      channelKind: "voice",
      icon: "bell",
      categoryId: TRIPS,
      isPrivate: true,
    });
    expect(stateAfter([{ kind: "open" }], edited)).toEqual(CREATE_CHANNEL_START);
    expect(CREATE_CHANNEL_START).toMatchObject({
      channelKind: "text",
      icon: null,
      categoryId: null,
      isPrivate: false,
      chosen: [],
    });
  });

  it("opens in the category whose plus asked for it, and the next plain opening in none", () => {
    const fromPlus = stateAfter([{ kind: "open", categoryId: TRIPS }]);
    expect(fromPlus).toEqual({ ...CREATE_CHANNEL_START, categoryId: TRIPS });
    expect(stateAfter([{ kind: "open", categoryId: null }], fromPlus)).toEqual(CREATE_CHANNEL_START);
    expect(stateAfter([{ kind: "open" }], fromPlus)).toEqual(CREATE_CHANNEL_START);
  });

  it("offers a text, a voice and an announcement channel, in that order", () => {
    expect(SCOPED_CHANNEL_KINDS).toEqual(["text", "voice", "announcement"]);
    expect(SCOPED_CHANNEL_KINDS.map(scopedChannelTypeOf)).toEqual(["text", "voice", "text"]);
  });

  it("sets, changes and clears the icon", () => {
    const chosen = stateAfter([{ kind: "icon", value: "flame" }]);
    expect(chosen.icon).toBe("flame");
    expect(stateAfter([{ kind: "icon", value: "dragon" }], chosen).icon).toBe("dragon");
    expect(stateAfter([{ kind: "icon", value: null }], chosen).icon).toBeNull();
  });

  it("picks and drops the members and roles of a private channel, each once", () => {
    const picked = stateAfter([
      { kind: "private", value: true },
      { kind: "grantee", grantee: ROLE, checked: true },
      { kind: "grantee", grantee: MEMBER, checked: true },
      { kind: "grantee", grantee: ROLE, checked: true },
    ]);
    expect(picked.chosen).toEqual([MEMBER, ROLE]);
    expect(stateAfter([{ kind: "grantee", grantee: ROLE, checked: false }], picked).chosen).toEqual([
      MEMBER,
    ]);
  });

  it("forgets who was picked when the switch goes off, for an open channel names nobody", () => {
    const picked = stateAfter([
      { kind: "private", value: true },
      { kind: "grantee", grantee: ROLE, checked: true },
    ]);
    expect(stateAfter([{ kind: "private", value: false }], picked)).toMatchObject({
      isPrivate: false,
      chosen: [],
    });
  });

  it("keeps who reads and writes a private channel when it becomes a voice channel and back", () => {
    const picked = stateAfter([
      { kind: "private", value: true },
      { kind: "grantee", grantee: ROLE, checked: true },
    ]);
    const voice = stateAfter([{ kind: "type", value: "voice" }], picked);
    expect(voice).toMatchObject({ channelKind: "voice", isPrivate: true, chosen: [ROLE] });
    expect(stateAfter([{ kind: "type", value: "text" }], voice)).toMatchObject({
      channelKind: "text",
      isPrivate: true,
      chosen: [ROLE],
    });
  });

  it("starts the picked list over on choosing the announcement kind or leaving it, and never makes one private", () => {
    const picked = stateAfter([
      { kind: "private", value: true },
      { kind: "grantee", grantee: ROLE, checked: true },
    ]);
    const announcement = stateAfter([{ kind: "type", value: "announcement" }], picked);
    expect(announcement).toMatchObject({ channelKind: "announcement", isPrivate: false, chosen: [] });
    // The private switch has no say over an announcement channel.
    expect(stateAfter([{ kind: "private", value: true }], announcement)).toEqual(announcement);
    const writers = stateAfter([{ kind: "grantee", grantee: MEMBER, checked: true }], announcement);
    expect(writers.chosen).toEqual([MEMBER]);
    expect(stateAfter([{ kind: "type", value: "text" }], writers)).toMatchObject({
      channelKind: "text",
      isPrivate: false,
      chosen: [],
    });
    expect(stateAfter([{ kind: "type", value: "voice" }], writers).chosen).toEqual([]);
  });

  it("chooses the announcement kind again without losing the writers picked", () => {
    const writers = stateAfter([
      { kind: "type", value: "announcement" },
      { kind: "grantee", grantee: ROLE, checked: true },
    ]);
    expect(stateAfter([{ kind: "type", value: "announcement" }], writers).chosen).toEqual([ROLE]);
  });

  it("clears the name's error once the name changes", () => {
    const failed = stateAfter([{ kind: "nameError", message: "No." }]);
    expect(failed.nameError).toBe("No.");
    expect(stateAfter([{ kind: "name", value: "n" }], failed).nameError).toBeNull();
  });

  it("locks everything but the category once the channel exists", () => {
    const made = stateAfter([{ kind: "created", channelId: CHANNEL_ID }], filled({ categoryId: TRIPS }));
    expect(made.createdChannelId).toBe(CHANNEL_ID);
    const after = stateAfter(
      [
        { kind: "name", value: "other" },
        { kind: "type", value: "announcement" },
        { kind: "icon", value: "flame" },
        { kind: "private", value: true },
        { kind: "grantee", grantee: ROLE, checked: true },
        { kind: "category", value: FOOD },
      ],
      made,
    );
    expect(after).toEqual({ ...made, categoryId: FOOD });
  });
});

describe("createChannelAccess", () => {
  it("is open, private or announcement by the kind and the switch", () => {
    expect(createChannelAccess(filled())).toEqual({ kind: "open" });
    expect(createChannelAccess(filled({ isPrivate: true, chosen: [ROLE] }))).toEqual({
      kind: "private",
      grantees: [ROLE],
    });
    expect(
      createChannelAccess(filled({ channelKind: "voice", isPrivate: true, chosen: [MEMBER] })),
    ).toEqual({ kind: "private", grantees: [MEMBER] });
    expect(createChannelAccess(filled({ channelKind: "announcement", chosen: [MEMBER] }))).toEqual({
      kind: "announcement",
      writers: [MEMBER],
    });
  });
});

describe("attemptCreateChannel", () => {
  it("sends nothing for a name that is empty or too long", async () => {
    await expect(attemptCreateChannel(filled({ name: " " }), SPACE_ID, enCatalog, false)).resolves.toEqual({
      kind: "nameError",
      message: TEXT.channelNameRequired,
    });
    await expect(
      attemptCreateChannel(filled({ name: "x".repeat(101) }), SPACE_ID, enCatalog, false),
    ).resolves.toEqual({ kind: "nameError", message: FORM.nameTooLong });
    expect(create).not.toHaveBeenCalled();
  });

  it("makes an open text channel from the trimmed name, and moves nothing without a category", async () => {
    const attempt = await attemptCreateChannel(filled(), SPACE_ID, enCatalog, false);

    expect(create).toHaveBeenCalledWith(
      scopedSpaceQueryStore,
      SPACE_ID,
      "photo-dump",
      { kind: "open" },
      "text",
      null,
    );
    expect(move).not.toHaveBeenCalled();
    expect(attempt).toEqual({ kind: "created", channelId: CHANNEL_ID, categoryError: null, unsynced: false });
  });

  it("makes a voice channel when the kind says so", async () => {
    await attemptCreateChannel(filled({ channelKind: "voice" }), SPACE_ID, enCatalog, false);
    expect(create).toHaveBeenCalledWith(
      scopedSpaceQueryStore,
      SPACE_ID,
      "photo-dump",
      { kind: "open" },
      "voice",
      null,
    );
  });

  it("gives the channel the icon chosen", async () => {
    await attemptCreateChannel(filled({ icon: "flame" }), SPACE_ID, enCatalog, false);
    expect(create).toHaveBeenCalledWith(
      scopedSpaceQueryStore,
      SPACE_ID,
      "photo-dump",
      { kind: "open" },
      "text",
      "flame",
    );
  });

  it("makes a private channel with the members and roles picked", async () => {
    await attemptCreateChannel(
      filled({ isPrivate: true, chosen: [ROLE, MEMBER] }),
      SPACE_ID,
      enCatalog,
      false,
    );
    expect(create).toHaveBeenCalledWith(
      scopedSpaceQueryStore,
      SPACE_ID,
      "photo-dump",
      { kind: "private", grantees: [ROLE, MEMBER] },
      "text",
      null,
    );
  });

  it("makes an announcement channel a text channel that everyone reads and the writers picked write", async () => {
    await attemptCreateChannel(
      filled({ channelKind: "announcement", chosen: [ROLE, MEMBER], icon: "bell" }),
      SPACE_ID,
      enCatalog,
      false,
    );
    expect(create).toHaveBeenCalledWith(
      scopedSpaceQueryStore,
      SPACE_ID,
      "photo-dump",
      { kind: "announcement", writers: [ROLE, MEMBER] },
      "text",
      "bell",
    );
  });

  it("makes an announcement channel with nobody picked, so only its creator, the owner and the Admins write", async () => {
    await attemptCreateChannel(filled({ channelKind: "announcement" }), SPACE_ID, enCatalog, false);
    expect(create).toHaveBeenCalledWith(
      scopedSpaceQueryStore,
      SPACE_ID,
      "photo-dump",
      { kind: "announcement", writers: [] },
      "text",
      null,
    );
  });

  it("never sends a private choice for an announcement channel, whatever the state held", async () => {
    await attemptCreateChannel(
      filled({ channelKind: "announcement", isPrivate: true, chosen: [ROLE] }),
      SPACE_ID,
      enCatalog,
      false,
    );
    expect(create.mock.calls[0]?.[3]).toEqual({ kind: "announcement", writers: [ROLE] });
  });

  it("moves the new channel to the end of the chosen category", async () => {
    scopedSpaceQueryStore.getState().replace(scopedChannelsKey(SPACE_ID), {
      kind: "channels",
      status: "ready",
      requestGeneration: 1,
      errorCode: null,
      spaceId: SPACE_ID,
      channels: [
        channel("1".repeat(64), TRIPS),
        channel("2".repeat(64), FOOD),
        channel("3".repeat(64), TRIPS),
        channel(CHANNEL_ID, null),
      ],
      categories: [
        { categoryId: TRIPS, name: "Trips" },
        { categoryId: FOOD, name: "Food" },
      ],
    });

    const attempt = await attemptCreateChannel(filled({ categoryId: TRIPS }), SPACE_ID, enCatalog, false);

    expect(move).toHaveBeenCalledTimes(1);
    expect(move).toHaveBeenCalledWith(scopedSpaceQueryStore, SPACE_ID, CHANNEL_ID, TRIPS, {
      afterChannelId: "3".repeat(64),
      beforeChannelId: null,
    });
    expect(create.mock.invocationCallOrder[0]).toBeLessThan(move.mock.invocationCallOrder[0]);
    expect(attempt).toEqual({ kind: "created", channelId: CHANNEL_ID, categoryError: null, unsynced: false });
  });

  it("moves into a category that has no channel yet as its first", async () => {
    await attemptCreateChannel(filled({ categoryId: FOOD }), SPACE_ID, enCatalog, false);
    expect(move).toHaveBeenCalledWith(scopedSpaceQueryStore, SPACE_ID, CHANNEL_ID, FOOD, {
      afterChannelId: null,
      beforeChannelId: null,
    });
  });

  it("makes no channel and moves nothing when the channel cannot be made", async () => {
    create.mockResolvedValue({ ok: false, errorCode: "scoped_rejected" });
    await expect(
      attemptCreateChannel(filled({ categoryId: TRIPS }), SPACE_ID, enCatalog, false),
    ).resolves.toEqual({ kind: "failed", message: TEXT.errorMessage("scoped_rejected") });
    expect(move).not.toHaveBeenCalled();
  });

  it("keeps the channel and says so when the move fails", async () => {
    move.mockResolvedValue({ ok: false, errorCode: "scoped_internal" });
    await expect(
      attemptCreateChannel(filled({ categoryId: TRIPS }), SPACE_ID, enCatalog, false),
    ).resolves.toEqual({
      kind: "created",
      channelId: CHANNEL_ID,
      categoryError: FORM.categorySaveFailed(TEXT.errorMessage("scoped_internal")),
      unsynced: false,
    });
  });

  it("repeats only the move once the channel exists", async () => {
    const attempt = await attemptCreateChannel(
      filled({ categoryId: TRIPS, createdChannelId: CHANNEL_ID, icon: "flame" }),
      SPACE_ID,
      enCatalog,
      false,
    );
    expect(create).not.toHaveBeenCalled();
    expect(move).toHaveBeenCalledTimes(1);
    expect(attempt).toEqual({ kind: "created", channelId: CHANNEL_ID, categoryError: null, unsynced: false });
  });

  it("moves and syncs in one call when the creator manages roles, never as two", async () => {
    await attemptCreateChannel(filled({ categoryId: TRIPS }), SPACE_ID, enCatalog, true);
    expect(sync).toHaveBeenCalledTimes(1);
    expect(sync).toHaveBeenCalledWith(scopedSpaceQueryStore, SPACE_ID, CHANNEL_ID, TRIPS, {
      afterChannelId: null,
      beforeChannelId: null,
    });
    expect(move).not.toHaveBeenCalled();
  });

  it("makes the plain move without manage_roles, and no move outside a category", async () => {
    await attemptCreateChannel(filled({ categoryId: TRIPS }), SPACE_ID, enCatalog, false);
    expect(move).toHaveBeenCalledTimes(1);
    await attemptCreateChannel(filled({ categoryId: null }), SPACE_ID, enCatalog, true);
    expect(sync).not.toHaveBeenCalled();
  });

  it("says so when the combined call fails", async () => {
    sync.mockResolvedValue({ ok: false, errorCode: "scoped_internal" });
    await expect(
      attemptCreateChannel(filled({ categoryId: TRIPS }), SPACE_ID, enCatalog, true),
    ).resolves.toEqual({
      kind: "created",
      channelId: CHANNEL_ID,
      categoryError: FORM.categorySaveFailed(TEXT.errorMessage("scoped_internal")),
      unsynced: false,
    });
  });

  it("reports a channel that was moved but not synced, so the dialog can say so", async () => {
    sync.mockResolvedValue({ ok: true, synced: false });
    await expect(
      attemptCreateChannel(filled({ categoryId: TRIPS }), SPACE_ID, enCatalog, true),
    ).resolves.toEqual({ kind: "created", channelId: CHANNEL_ID, categoryError: null, unsynced: true });
  });

  it("reports nothing unsynced for a plain move, or a synced one", async () => {
    const plain = await attemptCreateChannel(filled({ categoryId: TRIPS }), SPACE_ID, enCatalog, false);
    const synced = await attemptCreateChannel(filled({ categoryId: TRIPS }), SPACE_ID, enCatalog, true);
    expect([plain, synced].map((attempt) => attempt.kind === "created" && attempt.unsynced)).toEqual([false, false]);
  });
});
