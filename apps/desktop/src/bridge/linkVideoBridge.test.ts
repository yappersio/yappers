import { expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { linkVideoWrapperAvailable } from "./linkVideoBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

it("coalesces checks and retries a rejected or negative check after thirty seconds", async () => {
  vi.useFakeTimers();
  try {
    vi.mocked(invoke).mockRejectedValueOnce(new Error("offline")).mockResolvedValueOnce(false).mockResolvedValueOnce(true);
    const first = linkVideoWrapperAvailable();
    expect(linkVideoWrapperAvailable()).toBe(first);
    expect(await first).toBe(false);
    vi.advanceTimersByTime(30001);
    expect(await linkVideoWrapperAvailable()).toBe(false);
    vi.advanceTimersByTime(30001);
    expect(await linkVideoWrapperAvailable()).toBe(true);
    vi.advanceTimersByTime(60000);
    expect(await linkVideoWrapperAvailable()).toBe(true);
    expect(invoke).toHaveBeenCalledTimes(3);
  } finally { vi.useRealTimers(); }
});
