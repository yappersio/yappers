import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  closeLinkVideo,
  LINK_VIDEO_CLOSED_EVENT,
  linkVideoWindowSupported,
  listenForLinkVideoClosed,
  openLinkVideo,
} from "./linkVideoBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(listen).mockReset();
});

describe("the YouTube window bridge", () => {
  it("asks whether YouTube plays in a window here, and takes a refusal for no", async () => {
    vi.mocked(invoke).mockResolvedValueOnce(true);
    await expect(linkVideoWindowSupported()).resolves.toBe(true);
    expect(invoke).toHaveBeenCalledWith("link_video_window_supported");
    vi.mocked(invoke).mockResolvedValueOnce("yes");
    await expect(linkVideoWindowSupported()).resolves.toBe(false);
    vi.mocked(invoke).mockRejectedValueOnce(new Error("unknown command"));
    await expect(linkVideoWindowSupported()).resolves.toBe(false);
  });

  it("opens a video from its start for an owner, and passes a refusal on", async () => {
    vi.mocked(invoke).mockResolvedValueOnce(null);
    await openLinkVideo({ videoId: "dQw4w9WgXcQ", start: 43, owner: "embed-1" });
    expect(invoke).toHaveBeenCalledWith("link_video_open", {
      videoId: "dQw4w9WgXcQ",
      start: 43,
      owner: "embed-1",
    });
    vi.mocked(invoke).mockRejectedValueOnce({ code: "app_locked" });
    await expect(
      openLinkVideo({ videoId: "dQw4w9WgXcQ", start: null, owner: "embed-2" }),
    ).rejects.toEqual({ code: "app_locked" });
  });

  it("closes an owner's window, and a close that fails is no error", async () => {
    vi.mocked(invoke).mockRejectedValueOnce(new Error("gone"));
    await expect(closeLinkVideo("embed-1")).resolves.toBeUndefined();
    expect(invoke).toHaveBeenCalledWith("link_video_close", { owner: "embed-1" });
  });

  it("hands on the owner of a window that closed, and nothing else", async () => {
    let handler: ((message: { payload: unknown }) => void) | null = null;
    vi.mocked(listen).mockImplementation(async (event, callback) => {
      expect(event).toBe(LINK_VIDEO_CLOSED_EVENT);
      handler = callback as typeof handler;
      return () => undefined;
    });
    const closed = vi.fn();
    await listenForLinkVideoClosed(closed);
    handler!({ payload: "embed-1" });
    handler!({ payload: 7 });
    expect(closed).toHaveBeenCalledExactlyOnceWith("embed-1");
  });
});
