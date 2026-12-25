import { afterEach, describe, expect, it, vi } from "vitest";
import { cameraFrames, cameraFramesHideRotation, selectCameraFramePath } from "./cameraFrames";

describe("the camera frame path", () => {
  it("prefers the worker's own track processor, then the page's, then the video fallback", () => {
    expect(
      selectCameraFramePath({ workerTrackProcessor: true, pageTrackProcessor: true, hideRotation: false }),
    ).toBe("worker");
    expect(
      selectCameraFramePath({ workerTrackProcessor: false, pageTrackProcessor: true, hideRotation: false }),
    ).toBe("page");
    expect(
      selectCameraFramePath({ workerTrackProcessor: false, pageTrackProcessor: false, hideRotation: false }),
    ).toBe("video");
  });

  it("reads a phone's camera through a video element where its frames hide their rotation", () => {
    expect(
      selectCameraFramePath({ workerTrackProcessor: true, pageTrackProcessor: true, hideRotation: true }),
    ).toBe("video");
    const phone = (userAgent: string, frame: object) => {
      vi.stubGlobal("navigator", { userAgent });
      vi.stubGlobal("VideoFrame", { prototype: frame });
      return cameraFramesHideRotation();
    };
    const named = { rotation: 0 };
    expect(phone("Mozilla/5.0 (iPhone; CPU iPhone OS 27_0 like Mac OS X)", named)).toBe(true);
    expect(phone("Mozilla/5.0 (Linux; Android 12) Chrome/120.0.0.0", {})).toBe(true);
    expect(phone("Mozilla/5.0 (Linux; Android 16) Chrome/143.0.0.0", named)).toBe(false);
    expect(phone("Mozilla/5.0 (Windows NT 10.0; Win64; x64)", {})).toBe(false);
  });
});


afterEach(() => { vi.unstubAllGlobals(); vi.useRealTimers(); });
function setup(play = Promise.resolve()) {
  let callback: VideoFrameRequestCallback | undefined;
  const video = {
    videoWidth: 720, videoHeight: 1280,
    style: { cssText: "" }, srcObject: null,
    setAttribute: vi.fn(), play: vi.fn(() => play), pause: vi.fn(), remove: vi.fn(),
    requestVideoFrameCallback: vi.fn((next: VideoFrameRequestCallback) => { callback = next; return 1; }),
    cancelVideoFrameCallback: vi.fn(() => { callback = undefined; }),
  };
  const context = { drawImage: vi.fn() };
  const canvas = { width: 0, height: 0, getContext: vi.fn(() => context) };
  vi.stubGlobal("document", { createElement: (tag: string) => tag === "canvas" ? canvas : video, body: { append: vi.fn() }, hidden: false, addEventListener: vi.fn(), removeEventListener: vi.fn() });
  vi.stubGlobal("MediaStream", class { constructor(readonly tracks: unknown[]) {} });
  const frames: { timestamp: number }[] = [];
  const sources: unknown[] = [];
  vi.stubGlobal("VideoFrame", class { constructor(source: unknown, init: { timestamp: number }) { sources.push(source); frames.push(init); } });
  const track = Object.assign(new EventTarget(), { readyState: "live", stop: vi.fn() });
  const reader = cameraFrames(track as unknown as MediaStreamTrack).getReader();
  const frame = (now: number, mediaTime = now / 1_000) => { const current = callback; callback = undefined; current?.(now, { mediaTime } as VideoFrameCallbackMetadata); };
  return { video, canvas, context, sources, track, frames, reader, frame };
}
describe("WebKit camera frames", () => {
  it("rasterizes presented portrait pixels and follows video orientation changes", async () => {
    const { reader, video, canvas, context, sources, frame } = setup();
    const portrait = reader.read(); await Promise.resolve(); frame(100); await portrait;
    expect(context.drawImage).toHaveBeenLastCalledWith(video, 0, 0, 720, 1280);
    expect([canvas.width, canvas.height]).toEqual([720, 1280]);
    expect(sources).toEqual([canvas]);
    video.videoWidth = 1280; video.videoHeight = 720;
    const landscape = reader.read(); await Promise.resolve(); frame(180); await landscape;
    expect(context.drawImage).toHaveBeenLastCalledWith(video, 0, 0, 1280, 720);
    expect([canvas.width, canvas.height]).toEqual([1280, 720]);
    expect(sources).toEqual([canvas, canvas]);
    await reader.cancel();
    expect([canvas.width, canvas.height]).toEqual([0, 0]);
  });
  it("fails a stalled source instead of leaving a pending read forever", async () => {
    vi.useFakeTimers();
    const { reader, video } = setup();
    const failed = expect(reader.read()).rejects.toThrow("Camera did not deliver a frame");
    await vi.advanceTimersByTimeAsync(5_000);
    await failed;
    expect(video.remove).toHaveBeenCalledOnce();
  });
  it("does not count the time a phone's page or camera is paused as a stall", async () => {
    vi.useFakeTimers();
    const { reader, track, video, frame } = setup();
    const pending = reader.read();
    Object.assign(track, { muted: true });
    await vi.advanceTimersByTimeAsync(20_000);
    expect(video.remove).not.toHaveBeenCalled();
    Object.assign(track, { muted: false });
    frame(20_100);
    expect((await pending).done).toBe(false);
    await reader.cancel();
  });
  it("creates frames only for demand, at the camera's own rate", async () => {
    const { reader, video, frames, frame } = setup();
    expect(video.requestVideoFrameCallback).not.toHaveBeenCalled();
    const first = reader.read(); await Promise.resolve(); frame(0); await first;
    frame(80); expect(frames).toHaveLength(1);
    const second = reader.read(); await Promise.resolve(); frame(33); await second;
    expect(frames).toEqual([{ timestamp: 0 }, { timestamp: 33_000 }]);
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
