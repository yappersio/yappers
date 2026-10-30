import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { linkVideoBrowserRequired } from "./linkVideoBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
beforeEach(() => vi.mocked(invoke).mockReset());

describe("YouTube browser playback", () => {
  it("uses the host's platform policy", async () => {
    vi.mocked(invoke).mockResolvedValueOnce(true);
    await expect(linkVideoBrowserRequired()).resolves.toBe(true);
    expect(invoke).toHaveBeenCalledWith("link_video_browser_required");
    vi.mocked(invoke).mockResolvedValueOnce(false);
    await expect(linkVideoBrowserRequired()).resolves.toBe(false);
  });

  it("handles an unavailable host", async () => {
    vi.mocked(invoke).mockRejectedValueOnce(new Error("unavailable"));
    await expect(linkVideoBrowserRequired()).resolves.toBe(false);
  });
});
