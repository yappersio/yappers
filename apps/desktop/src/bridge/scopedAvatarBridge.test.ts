import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedClearSpaceAvatar,
  scopedFetchSpaceAvatar,
  scopedSetSpaceAvatar,
  scopedSpaceAvatarImage,
} from "./scopedAvatarBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const SPACE_ID = "1".repeat(64);
const OPERATION_ID = "2".repeat(64);
const AVATAR_BASE64 = "aGVsbG8=";

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("scopedSetSpaceAvatar/scopedClearSpaceAvatar", () => {
  it("scopedSetSpaceAvatar pre-validates spaceId and passes avatarBase64 through", async () => {
    await expect(scopedSetSpaceAvatar("bad", AVATAR_BASE64)).rejects.toThrow("spaceId is invalid");

    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    const response = await scopedSetSpaceAvatar(SPACE_ID, AVATAR_BASE64);
    expect(invoke).toHaveBeenLastCalledWith("scoped_set_space_avatar", {
      spaceId: SPACE_ID,
      avatarBase64: AVATAR_BASE64,
    });
    expect(response).toEqual({ operationId: OPERATION_ID });
  });

  it("scopedClearSpaceAvatar passes spaceId through", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    await scopedClearSpaceAvatar(SPACE_ID);
    expect(invoke).toHaveBeenCalledWith("scoped_clear_space_avatar", { spaceId: SPACE_ID });
  });
});

describe("scopedSpaceAvatarImage", () => {
  const image = {
    mediaType: "image/png",
    pixelWidth: 128,
    pixelHeight: 128,
    dataBase64: AVATAR_BASE64,
  };

  it("returns null when the Space has no avatar", async () => {
    vi.mocked(invoke).mockResolvedValue({ image: null });
    const response = await scopedSpaceAvatarImage(SPACE_ID);
    expect(invoke).toHaveBeenCalledWith("scoped_space_avatar_image", { spaceId: SPACE_ID });
    expect(response).toEqual({ image: null });
  });

  it("returns the parsed image when present", async () => {
    vi.mocked(invoke).mockResolvedValue({ image });
    const response = await scopedSpaceAvatarImage(SPACE_ID);
    expect(response).toEqual({ image });
  });

  it.each([
    ["extra image key", { image: { ...image, extra: true } }],
    ["pixelWidth over u16", { image: { ...image, pixelWidth: 70_000 } }],
    ["empty dataBase64", { image: { ...image, dataBase64: "" } }],
    ["extra top-level key", { image: null, extra: true }],
  ])("rejects: %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedSpaceAvatarImage(SPACE_ID)).rejects.toThrow();
  });
});

describe("scopedFetchSpaceAvatar", () => {
  it("returns fetched true whether freshly downloaded or already local", async () => {
    vi.mocked(invoke).mockResolvedValue({ fetched: true });
    const response = await scopedFetchSpaceAvatar(SPACE_ID);
    expect(invoke).toHaveBeenCalledWith("scoped_fetch_space_avatar", { spaceId: SPACE_ID });
    expect(response).toEqual({ fetched: true });
  });

  it("rejects a non-boolean fetched field", async () => {
    vi.mocked(invoke).mockResolvedValue({ fetched: "yes" });
    await expect(scopedFetchSpaceAvatar(SPACE_ID)).rejects.toThrow();
  });
});
