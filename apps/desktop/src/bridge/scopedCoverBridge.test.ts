import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedChannelCoverImage,
  scopedClearChannelCover,
  scopedClearSpaceBanner,
  scopedFetchChannelCover,
  scopedFetchSpaceBanner,
  scopedSetChannelCover,
  scopedSetSpaceBanner,
  scopedSpaceBannerImage,
} from "./scopedCoverBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const SPACE_ID = "1".repeat(64);
const CHANNEL_ID = "2".repeat(64);
const OPERATION_ID = "3".repeat(64);

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("setting and clearing a banner or a cover", () => {
  it("sends the image and focal point, or null to keep the image", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    await scopedSetSpaceBanner(SPACE_ID, { imageBase64: "aGVsbG8=", focalX: 20, focalY: 80 });
    expect(invoke).toHaveBeenLastCalledWith("scoped_set_space_banner", {
      spaceId: SPACE_ID, imageBase64: "aGVsbG8=", focalX: 20, focalY: 80,
    });
    await scopedSetChannelCover(SPACE_ID, CHANNEL_ID, { imageBase64: null, focalX: 0, focalY: 100 });
    expect(invoke).toHaveBeenLastCalledWith("scoped_set_channel_cover", {
      spaceId: SPACE_ID, channelId: CHANNEL_ID, imageBase64: null, focalX: 0, focalY: 100,
    });
  });

  it("refuses bad ids, an empty image and a focal point off the 0 to 100 grid before invoking", async () => {
    await expect(scopedSetSpaceBanner("bad", { imageBase64: null, focalX: 1, focalY: 1 })).rejects.toThrow("spaceId");
    await expect(scopedSetChannelCover(SPACE_ID, "bad", { imageBase64: null, focalX: 1, focalY: 1 })).rejects.toThrow("channelId");
    await expect(scopedSetSpaceBanner(SPACE_ID, { imageBase64: "", focalX: 1, focalY: 1 })).rejects.toThrow("imageBase64");
    await expect(scopedSetSpaceBanner(SPACE_ID, { imageBase64: null, focalX: 101, focalY: 1 })).rejects.toThrow("focalX");
    await expect(scopedSetSpaceBanner(SPACE_ID, { imageBase64: null, focalX: 1, focalY: 0.5 })).rejects.toThrow("focalY");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("clears with the ids alone", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    await scopedClearSpaceBanner(SPACE_ID);
    expect(invoke).toHaveBeenLastCalledWith("scoped_clear_space_banner", { spaceId: SPACE_ID });
    await scopedClearChannelCover(SPACE_ID, CHANNEL_ID);
    expect(invoke).toHaveBeenLastCalledWith("scoped_clear_channel_cover", { spaceId: SPACE_ID, channelId: CHANNEL_ID });
  });

  it("refuses an answer without an operation id", async () => {
    vi.mocked(invoke).mockResolvedValue({});
    await expect(scopedClearSpaceBanner(SPACE_ID)).rejects.toThrow();
  });
});

describe("reading and fetching the image", () => {
  const image = { mediaType: "image/jpeg", pixelWidth: 1600, pixelHeight: 400, dataBase64: "aGVsbG8=" };

  it("reads an image, or null when none is set", async () => {
    vi.mocked(invoke).mockResolvedValue({ image });
    await expect(scopedSpaceBannerImage(SPACE_ID)).resolves.toEqual({ image });
    expect(invoke).toHaveBeenLastCalledWith("scoped_space_banner_image", { spaceId: SPACE_ID });
    vi.mocked(invoke).mockResolvedValue({ image: null });
    await expect(scopedChannelCoverImage(SPACE_ID, CHANNEL_ID)).resolves.toEqual({ image: null });
    expect(invoke).toHaveBeenLastCalledWith("scoped_channel_cover_image", { spaceId: SPACE_ID, channelId: CHANNEL_ID });
  });

  it("refuses an image with an extra key or an empty body", async () => {
    vi.mocked(invoke).mockResolvedValue({ image: { ...image, extra: 1 } });
    await expect(scopedSpaceBannerImage(SPACE_ID)).rejects.toThrow();
    vi.mocked(invoke).mockResolvedValue({ image: { ...image, dataBase64: "" } });
    await expect(scopedChannelCoverImage(SPACE_ID, CHANNEL_ID)).rejects.toThrow();
  });

  it("fetches and reads the answer", async () => {
    vi.mocked(invoke).mockResolvedValue({ fetched: true });
    await expect(scopedFetchSpaceBanner(SPACE_ID)).resolves.toEqual({ fetched: true });
    expect(invoke).toHaveBeenLastCalledWith("scoped_fetch_space_banner", { spaceId: SPACE_ID });
    await expect(scopedFetchChannelCover(SPACE_ID, CHANNEL_ID)).resolves.toEqual({ fetched: true });
    expect(invoke).toHaveBeenLastCalledWith("scoped_fetch_channel_cover", { spaceId: SPACE_ID, channelId: CHANNEL_ID });
    vi.mocked(invoke).mockResolvedValue({ fetched: "yes" });
    await expect(scopedFetchSpaceBanner(SPACE_ID)).rejects.toThrow();
  });
});
