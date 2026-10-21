import { afterEach, describe, expect, it, vi } from "vitest";
import { cameraFrames } from "./cameraFrames";

afterEach(() => { vi.unstubAllGlobals(); vi.useRealTimers(); });
function setup(play = Promise.resolve()) {
  let callback: VideoFrameRequestCallback | undefined;
  const video = {
    style: { cssText: "" }, srcObject: null,
    setAttribute: vi.fn(), play: vi.fn(() => play), pause: vi.fn(), remove: vi.fn(),
    requestVideoFrameCallback: vi.fn((next: VideoFrameRequestCallback) => { callback = next; return 1; }),
    cancelVideoFrameCallback: vi.fn(() => { callback = undefined; }),
  };
  vi.stubGlobal("document", { createElement: () => video, body: { append: vi.fn() } });
  vi.stubGlobal("MediaStream", class { constructor(readonly tracks: unknown[]) {} });
  const frames: { timestamp: number }[] = [];
  vi.stubGlobal("VideoFrame", class { constructor(_source: unknown, init: { timestamp: number }) { frames.push(init); } });
  const track = Object.assign(new EventTarget(), { readyState: "live", stop: vi.fn() });
  const reader = cameraFrames(track as unknown as MediaStreamTrack).getReader();
  const frame = (now: number, mediaTime = now / 1_000) => { const current = callback; callback = undefined; current?.(now, { mediaTime } as VideoFrameCallbackMetadata); };
  return { video, track, frames, reader, frame };
}
describe("WebKit camera frames", () => {
  it("fails a stalled source instead of leaving a pending read forever", async () => {
    vi.useFakeTimers();
    const { reader, video } = setup();
    const failed = expect(reader.read()).rejects.toThrow("Camera did not deliver a frame");
    await vi.advanceTimersByTimeAsync(5_000);
    await failed;
    expect(video.remove).toHaveBeenCalledOnce();
  });
  it("creates frames only for demand and caps capture to 15 fps", async () => {
    const { reader, video, frames, frame } = setup();
    expect(video.requestVideoFrameCallback).not.toHaveBeenCalled();
    const first = reader.read(); await Promise.resolve(); frame(0); await first;
    frame(80); expect(frames).toHaveLength(1);
    const second = reader.read(); await Promise.resolve(); frame(20); expect(frames).toHaveLength(1);
    frame(70); await second;
    expect(frames).toEqual([{ timestamp: 0 }, { timestamp: 70_000 }]);
    await reader.cancel();
  });
  it("cancels pending callbacks and detaches video without stopping the caller's track", async () => {
    const { reader, track, video, frames, frame } = setup();
    const pending = reader.read();
    await Promise.resolve();
    await reader.cancel(); await pending;
    frame(100);
    expect(frames).toHaveLength(0);
    expect(video.cancelVideoFrameCallback).toHaveBeenCalledOnce();
    expect(video.srcObject).toBeNull();
    expect(video.remove).toHaveBeenCalledOnce();
    expect(track.stop).not.toHaveBeenCalled();
  });
  it("advances live camera timestamps when WebKit reports a constant mediaTime", async () => {
    const { reader, frames, frame } = setup();
    const first = reader.read(); await Promise.resolve(); frame(100, 0); await first;
    const second = reader.read(); await Promise.resolve(); frame(180, 0); await second;
    expect(frames).toEqual([{ timestamp: 100_000 }, { timestamp: 180_000 }]);
    await reader.cancel();
  });
  it("closes a pending read when the source ends", async () => {
    const { reader, track, video } = setup();
    const pending = reader.read(); track.dispatchEvent(new Event("ended"));
    expect(await pending).toEqual({ done: true, value: undefined });
    expect(video.remove).toHaveBeenCalledOnce();
  });
  it("surfaces playback failure and releases the video", async () => {
    const { reader, video } = setup(Promise.reject(new Error("play denied")));
    await expect(reader.read()).rejects.toThrow("play denied");
    expect(video.remove).toHaveBeenCalledOnce();
  });
});
