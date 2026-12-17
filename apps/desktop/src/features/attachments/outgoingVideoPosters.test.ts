import { beforeEach, describe, expect, it, vi } from "vitest";

const source = vi.hoisted(() => vi.fn());
vi.mock("../../bridge/attachmentThumbnailsBridge", () => ({ attachmentSelectionVideoSource: source }));

import { outgoingVideoPosters, posterBase64 } from "./outgoingVideoPosters";

const target = { kind: "spaceChannel" as const, spaceId: "s", channelId: "c" };
const selection = { selectionToken: "t", generation: 1 };

describe("outgoingVideoPosters", () => {
  beforeEach(() => source.mockReset());

  it("draws a poster for each video of the selection and leaves the other files alone", async () => {
    source.mockResolvedValue(new ArrayBuffer(8));
    const draw = vi.fn(async () => new Uint8Array([0xff, 0xd8, 0xff, 1]));
    const posters = await outgoingVideoPosters(
      target, selection, [{ fileName: "a.txt" }, { fileName: "clip.mp4" }, { fileName: "b.png" }, { fileName: "talk.webm" }], draw);
    expect(posters).toEqual([{ fileIndex: 1, jpeg: "/9j/AQ==" }, { fileIndex: 3, jpeg: "/9j/AQ==" }]);
    expect(source.mock.calls.map((call) => call[2])).toEqual([1, 3]);
  });

  it("sends a video without a poster when its frame cannot be drawn, its bytes are empty or the host refuses", async () => {
    source.mockResolvedValueOnce(new ArrayBuffer(0)).mockResolvedValueOnce(new ArrayBuffer(8)).mockRejectedValueOnce(new Error("gone"));
    const draw = vi.fn(async () => null);
    const posters = await outgoingVideoPosters(
      target, selection, [{ fileName: "a.mp4" }, { fileName: "b.mp4" }, { fileName: "c.mp4" }], draw);
    expect(posters).toEqual([]);
    expect(draw).toHaveBeenCalledTimes(1);
  });

  it("gives at most four videos a poster", async () => {
    source.mockResolvedValue(new ArrayBuffer(8));
    const draw = vi.fn(async () => new Uint8Array([1]));
    const files = Array.from({ length: 7 }, (_, index) => ({ fileName: `v${index}.mp4` }));
    expect(await outgoingVideoPosters(target, selection, files, draw)).toHaveLength(4);
  });

  it("skips a video source over 16 MiB without handing it to the poster drawer", async () => {
    source.mockResolvedValue(new ArrayBuffer(16 * 1024 * 1024 + 1));
    const draw = vi.fn(async () => new Uint8Array([1]));
    expect(await outgoingVideoPosters(target, selection, [{ fileName: "long.mp4" }], draw)).toEqual([]);
    expect(draw).not.toHaveBeenCalled();
  });

  it("cancels the remaining videos when the selection disappears", async () => {
    source.mockRejectedValueOnce({ code: "space_attachment_selection_expired" }).mockResolvedValue(new ArrayBuffer(8));
    const draw = vi.fn(async () => new Uint8Array([1]));
    expect(await outgoingVideoPosters(
      target, selection, [{ fileName: "a.mp4" }, { fileName: "b.mp4" }], draw,
    )).toEqual([]);
    expect(source).toHaveBeenCalledTimes(1);
    expect(draw).not.toHaveBeenCalled();
  });

  it("stops between videos when the selection is no longer current", async () => {
    source.mockResolvedValue(new ArrayBuffer(8));
    const draw = vi.fn(async () => new Uint8Array([1]));
    let current = true;
    const live = () => current;
    draw.mockImplementationOnce(async () => { current = false; return new Uint8Array([1]); });
    expect(await outgoingVideoPosters(
      target, selection, [{ fileName: "a.mp4" }, { fileName: "b.mp4" }], draw, live,
    )).toHaveLength(1);
    expect(source).toHaveBeenCalledTimes(1);
  });
});

describe("posterBase64", () => {
  it("is standard base64, also past the chunk size", () => {
    expect(posterBase64(new Uint8Array([0xff, 0xd8, 0xff]))).toBe("/9j/");
    const big = new Uint8Array(0x8000 * 2 + 5).fill(65);
    expect(atob(posterBase64(big))).toBe("A".repeat(big.length));
  });
});
