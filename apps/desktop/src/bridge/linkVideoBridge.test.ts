import { expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { canLoadVideo, connectLinkVideo, linkVideoWrapperAvailable } from "./linkVideoBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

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

it("checks the direct hostname even when the wrapper itself is cached", async () => {
  vi.mocked(invoke).mockReset().mockResolvedValueOnce(false).mockRejectedValueOnce(new Error("offline"));
  expect(await canLoadVideo("cdn.example.org")).toBe(false);
  expect(await canLoadVideo("cdn.example.org")).toBe(false);
  expect(invoke).toHaveBeenCalledTimes(2);
  expect(invoke).toHaveBeenCalledWith("link_video_public_host", { host: "cdn.example.org" });
});

it("attaches after subscribing and ignores commands from stale panes and other instances", async () => {
  const stop = vi.fn();
  const receive = vi.fn();
  vi.mocked(listen).mockResolvedValueOnce(stop);
  vi.mocked(invoke).mockReset().mockResolvedValue(undefined);
  const pane = connectLinkVideo("one", receive);
  await Promise.resolve();
  expect(invoke).toHaveBeenCalledWith("webxdc_video_event", {
    instance: "one", session: expect.stringMatching(/^[a-f0-9]{32}$/), event: { type: "ready" },
  });
  const token = (vi.mocked(invoke).mock.calls[0]![1] as { session: string }).session;
  const deliver = vi.mocked(listen).mock.calls[0]![1];
  const send = (instance: string, session: string) => deliver({
    event: "webxdc-link-video", id: 1, payload: { instance, session, id: 1, command: { action: "play" } },
  });
  send("one", "stale");
  send("another", token);
  expect(receive).not.toHaveBeenCalled();
  send("one", token);
  pane.close();
  send("one", token);
  await Promise.resolve();
  expect(receive).toHaveBeenCalledOnce();
  expect(stop).toHaveBeenCalledOnce();
});
