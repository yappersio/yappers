import { describe, expect, it, vi } from "vitest";
import { receiveFrameSource, sendFrameSource } from "./frameChannel";

describe("worker frame channel", () => {
  it("uses real transferable ports, reads only on demand, and cancels capture", async () => {
    // Node has no VideoFrame; ArrayBuffer exercises the same transferable ownership boundary.
    const frames: Array<ArrayBuffer & { close: ReturnType<typeof vi.fn> }> = [];
    const cancelled = vi.fn();
    const pull = vi.fn((controller: ReadableStreamDefaultController<VideoFrame>) => {
      const frame = Object.assign(new ArrayBuffer(4), { close: vi.fn() });
      frames.push(frame);
      controller.enqueue(frame as unknown as VideoFrame);
    });
    const source = sendFrameSource(new ReadableStream({ pull, cancel: cancelled }, { highWaterMark: 0 }));
    const port = structuredClone(source.port, { transfer: [source.port] });
    const reader = receiveFrameSource(port).getReader();
    expect(pull).not.toHaveBeenCalled();
    expect((await reader.read()).value).toBeInstanceOf(ArrayBuffer);
    expect(pull).toHaveBeenCalledTimes(1);
    expect(frames[0]?.byteLength).toBe(0);
    expect(frames[0]?.close).toHaveBeenCalledOnce();
    expect((await reader.read()).value).toBeInstanceOf(ArrayBuffer);
    expect(pull).toHaveBeenCalledTimes(2);
    await reader.cancel();
    await vi.waitFor(() => expect(cancelled).toHaveBeenCalledOnce());
    source.cancel();
  });

  it("propagates source failure instead of leaving a worker read pending", async () => {
    const source = sendFrameSource(new ReadableStream<VideoFrame>({
      pull(controller) { controller.error(new Error("capture ended")); },
    }, { highWaterMark: 0 }));
    const reader = receiveFrameSource(source.port).getReader();
    await expect(reader.read()).rejects.toThrow("capture ended");
    source.cancel();
  });

  it("closes an untransferable frame and reports the transfer failure", async () => {
    const close = vi.fn();
    const cancelled = vi.fn();
    const source = sendFrameSource(new ReadableStream<VideoFrame>({
      pull(controller) { controller.enqueue({ close } as unknown as VideoFrame); },
      cancel: cancelled,
    }, { highWaterMark: 0 }));
    const reader = receiveFrameSource(source.port).getReader();
    await expect(reader.read()).rejects.toThrow();
    expect(close).toHaveBeenCalledOnce();
    expect(cancelled).toHaveBeenCalledOnce();
    source.cancel();
  });
});
