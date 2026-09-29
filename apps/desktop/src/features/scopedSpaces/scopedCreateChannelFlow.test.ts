import { beforeEach, describe, expect, it, vi } from "vitest";

import type { ScopedChannelGrantee } from "../../bridge/scopedChannelAccessBridge";
import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";

import { moveScopedChannelAction } from "./scopedCategoryActions";
import {
  attemptCreateChannel,
  channelNameError,
  CREATE_CHANNEL_START,
  createChannelReducer,
  listedCategoryId,
  type CreateChannelAction,
  type CreateChannelState,
} from "./scopedCreateChannelFlow";
import { createScopedChannelAction } from "./scopedSpaceActions";
import { scopedChannelsKey } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

vi.mock("./scopedSpaceActions", () => ({ createScopedChannelAction: vi.fn() }));
vi.mock("./scopedCategoryActions", () => ({ moveScopedChannelAction: vi.fn() }));

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);
const TRIPS = "c".repeat(64);
const FOOD = "d".repeat(64);
const TEXT = enCatalog.scopedSpaces;
const FORM = enCatalog.createForms;
const create = vi.mocked(createScopedChannelAction);
const move = vi.mocked(moveScopedChannelAction);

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
  it("starts every opening with a public text channel and no category", () => {
    const edited = stateAfter([
      { kind: "name", value: "news" },
      { kind: "type", value: "voice" },
      { kind: "category", value: TRIPS },
      { kind: "private", value: true },
    ]);
    expect(edited).toMatchObject({
      name: "news",
      channelType: "voice",
      categoryId: TRIPS,
      isPrivate: true,
    });
    expect(stateAfter([{ kind: "open" }], edited)).toEqual(CREATE_CHANNEL_START);
    expect(CREATE_CHANNEL_START).toMatchObject({
      channelType: "text",
      categoryId: null,
      isPrivate: false,
      chosen: [],
    });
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
        { kind: "type", value: "voice" },
        { kind: "private", value: true },
        { kind: "grantee", grantee: ROLE, checked: true },
        { kind: "category", value: FOOD },
      ],
      made,
    );
    expect(after).toEqual({ ...made, categoryId: FOOD });
  });
});

describe("attemptCreateChannel", () => {
  it("sends nothing for a name that is empty or too long", async () => {
    await expect(attemptCreateChannel(filled({ name: " " }), SPACE_ID, enCatalog)).resolves.toEqual({
      kind: "nameError",
      message: TEXT.channelNameRequired,
    });
    await expect(
      attemptCreateChannel(filled({ name: "x".repeat(101) }), SPACE_ID, enCatalog),
    ).resolves.toEqual({ kind: "nameError", message: FORM.nameTooLong });
    expect(create).not.toHaveBeenCalled();
  });

  it("makes an open text channel from the trimmed name, and moves nothing without a category", async () => {
    const attempt = await attemptCreateChannel(filled(), SPACE_ID, enCatalog);

    expect(create).toHaveBeenCalledWith(scopedSpaceQueryStore, SPACE_ID, "photo-dump", { kind: "open" }, "text");
    expect(move).not.toHaveBeenCalled();
    expect(attempt).toEqual({ kind: "created", channelId: CHANNEL_ID, categoryError: null });
  });

  it("makes a voice channel when the type says so", async () => {
    await attemptCreateChannel(filled({ channelType: "voice" }), SPACE_ID, enCatalog);
    expect(create).toHaveBeenCalledWith(scopedSpaceQueryStore, SPACE_ID, "photo-dump", { kind: "open" }, "voice");
  });

  it("makes a private channel with the members and roles picked", async () => {
    await attemptCreateChannel(
      filled({ isPrivate: true, chosen: [ROLE, MEMBER] }),
      SPACE_ID,
      enCatalog,
    );
    expect(create).toHaveBeenCalledWith(
      scopedSpaceQueryStore,
      SPACE_ID,
      "photo-dump",
      { kind: "private", grantees: [ROLE, MEMBER] },
      "text",
    );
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

    const attempt = await attemptCreateChannel(filled({ categoryId: TRIPS }), SPACE_ID, enCatalog);

    expect(move).toHaveBeenCalledTimes(1);
    expect(move).toHaveBeenCalledWith(scopedSpaceQueryStore, SPACE_ID, CHANNEL_ID, TRIPS, {
      afterChannelId: "3".repeat(64),
      beforeChannelId: null,
    });
    expect(create.mock.invocationCallOrder[0]).toBeLessThan(move.mock.invocationCallOrder[0]);
    expect(attempt).toEqual({ kind: "created", channelId: CHANNEL_ID, categoryError: null });
  });

  it("moves into a category that has no channel yet as its first", async () => {
    await attemptCreateChannel(filled({ categoryId: FOOD }), SPACE_ID, enCatalog);
    expect(move).toHaveBeenCalledWith(scopedSpaceQueryStore, SPACE_ID, CHANNEL_ID, FOOD, {
      afterChannelId: null,
      beforeChannelId: null,
    });
  });

  it("makes no channel and moves nothing when the channel cannot be made", async () => {
    create.mockResolvedValue({ ok: false, errorCode: "scoped_rejected" });
    await expect(
      attemptCreateChannel(filled({ categoryId: TRIPS }), SPACE_ID, enCatalog),
    ).resolves.toEqual({ kind: "failed", message: TEXT.errorMessage("scoped_rejected") });
    expect(move).not.toHaveBeenCalled();
  });

  it("keeps the channel and says so when the move fails", async () => {
    move.mockResolvedValue({ ok: false, errorCode: "scoped_internal" });
    await expect(
      attemptCreateChannel(filled({ categoryId: TRIPS }), SPACE_ID, enCatalog),
    ).resolves.toEqual({
      kind: "created",
      channelId: CHANNEL_ID,
      categoryError: FORM.categorySaveFailed(TEXT.errorMessage("scoped_internal")),
    });
  });

  it("repeats only the move once the channel exists", async () => {
    const attempt = await attemptCreateChannel(
      filled({ categoryId: TRIPS, createdChannelId: CHANNEL_ID }),
      SPACE_ID,
      enCatalog,
    );
    expect(create).not.toHaveBeenCalled();
    expect(move).toHaveBeenCalledTimes(1);
    expect(attempt).toEqual({ kind: "created", channelId: CHANNEL_ID, categoryError: null });
  });
});
