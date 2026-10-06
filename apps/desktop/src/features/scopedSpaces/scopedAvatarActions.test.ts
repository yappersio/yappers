import { beforeEach, describe, expect, it, vi } from "vitest";

import { scopedClearSpaceAvatar, scopedSetSpaceAvatar } from "../../bridge/scopedAvatarBridge";
import { scopedListSpaces } from "../../bridge/scopedSpacesBridge";

import {
  clearScopedSpaceAvatarAction,
  encodeScopedSpaceAvatar,
  setScopedSpaceAvatarAction,
  SCOPED_SPACE_AVATAR_MAX_BYTES,
} from "./scopedAvatarActions";
import { SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

vi.mock("../../bridge/scopedAvatarBridge", () => ({
  scopedSetSpaceAvatar: vi.fn(),
  scopedClearSpaceAvatar: vi.fn(),
  scopedSpaceAvatarImage: vi.fn(),
  scopedFetchSpaceAvatar: vi.fn(),
}));
vi.mock("../../bridge/scopedSpacesBridge", () => ({
  scopedListSpaces: vi.fn(),
  scopedCreateSpace: vi.fn(),
  scopedSpaceChannels: vi.fn(),
  scopedCreateChannel: vi.fn(),
  scopedSpaceMembersPage: vi.fn(),
}));

const SPACE_ID = "a".repeat(64);

beforeEach(() => {
  vi.mocked(scopedSetSpaceAvatar).mockReset();
  vi.mocked(scopedClearSpaceAvatar).mockReset();
  vi.mocked(scopedListSpaces).mockReset().mockResolvedValue({ spaces: [], syncing: [] });
});

describe("encodeScopedSpaceAvatar", () => {
  it("accepts a small PNG payload and returns base64", () => {
    const result = encodeScopedSpaceAvatar(Uint8Array.of(1, 2, 3), "image/png");
    expect(result).toEqual({ kind: "valid", avatarBase64: "AQID" });
  });

  it("accepts JPEG too", () => {
    const result = encodeScopedSpaceAvatar(new Uint8Array([9]), "image/jpeg");
    expect(result.kind).toBe("valid");
  });

  it("rejects an unsupported media type", () => {
    expect(encodeScopedSpaceAvatar(new Uint8Array([1]), "image/gif")).toEqual({
      kind: "invalid",
      reason: "type",
    });
  });

  it("rejects an empty payload", () => {
    expect(encodeScopedSpaceAvatar(new Uint8Array([]), "image/png")).toEqual({
      kind: "invalid",
      reason: "empty",
    });
  });

  it("rejects a payload over the size cap", () => {
    const oversized = new Uint8Array(SCOPED_SPACE_AVATAR_MAX_BYTES + 1);
    expect(encodeScopedSpaceAvatar(oversized, "image/png")).toEqual({
      kind: "invalid",
      reason: "too_large",
    });
  });
});

describe("setScopedSpaceAvatarAction", () => {
  it("calls the bridge with the Space id and base64 payload then refreshes the Space list", async () => {
    vi.mocked(scopedSetSpaceAvatar).mockResolvedValue({ operationId: "o".repeat(64) });
    const store = createScopedSpaceQueryStore();

    const result = await setScopedSpaceAvatarAction(store, SPACE_ID, "QUJD");

    expect(scopedSetSpaceAvatar).toHaveBeenCalledWith(SPACE_ID, "QUJD");
    expect(scopedListSpaces).toHaveBeenCalledTimes(1);
    expect(result).toEqual({ ok: true });
    expect(store.getState().entries[SCOPED_SPACE_LIST_KEY]?.kind).toBe("spaceList");
  });

  it("surfaces the bridge's own error code without refetching", async () => {
    vi.mocked(scopedSetSpaceAvatar).mockRejectedValue({ code: "scoped_invalid_input" });
    const store = createScopedSpaceQueryStore();

    const result = await setScopedSpaceAvatarAction(store, SPACE_ID, "QUJD");

    expect(result).toEqual({ ok: false, errorCode: "scoped_invalid_input" });
    expect(scopedListSpaces).not.toHaveBeenCalled();
  });
});

describe("clearScopedSpaceAvatarAction", () => {
  it("calls the bridge with the Space id then refreshes the Space list", async () => {
    vi.mocked(scopedClearSpaceAvatar).mockResolvedValue({ operationId: "o".repeat(64) });
    const store = createScopedSpaceQueryStore();

    const result = await clearScopedSpaceAvatarAction(store, SPACE_ID);

    expect(scopedClearSpaceAvatar).toHaveBeenCalledWith(SPACE_ID);
    expect(scopedListSpaces).toHaveBeenCalledTimes(1);
    expect(result).toEqual({ ok: true });
  });
});
