import { afterEach, describe, expect, it, vi } from "vitest";

import { WORKER_IDLE_MS, createEffectsClient } from "./effectsClient";
import type { EffectsRequest, EffectsResponse } from "./workerRuntime";

afterEach(() => vi.unstubAllGlobals());

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: Error) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
function bitmap(width = 40, height = 20) {
  return { width, height, close: vi.fn() } as unknown as ImageBitmap & { close: ReturnType<typeof vi.fn> };
}
function dom() {
  const canvases: Array<{ width: number; height: number }> = [];
  let blobCallback!: BlobCallback;
  const encoding = deferred<void>();
  vi.stubGlobal("document", {
    createElement: () => {
      const canvas = {
        width: 0, height: 0,
        getContext: () => ({ drawImage: vi.fn() }),
        toBlob(callback: BlobCallback) { blobCallback = callback; encoding.resolve(); },
      };
      canvases.push(canvas);
      return canvas;
    },
  });
  return { canvases, encoding, finishEncode: (blob: Blob | null) => blobCallback(blob) };
}
const blur = { kind: "blur", width: 40, height: 20, downscale: 2, radius: 1 } as const;

describe("effects main-thread scratch ownership", () => {
  it.each([false, true])("keeps all blur surfaces alive through a deferred snapshot, then releases them (failure=%s)", async (fail) => {
    const h = dom();
    const entered = deferred<void>();
    const snapshot = deferred<ImageBitmap>();
    vi.stubGlobal("createImageBitmap", () => { entered.resolve(); return snapshot.promise; });
    const input = bitmap(), output = bitmap();
    const task = createEffectsClient(() => null).bake(blur, [input]);
    const completion = fail ? expect(task).rejects.toThrow("snapshot failed") : expect(task).resolves.toBe(output);
    await entered.promise;
    expect(h.canvases).toHaveLength(4);
    expect(h.canvases.every(canvas => canvas.width > 0 && canvas.height > 0)).toBe(true);
    expect(input.close).not.toHaveBeenCalled();
    if (fail) snapshot.reject(new Error("snapshot failed")); else snapshot.resolve(output);
    await completion;
    expect(h.canvases.map(canvas => [canvas.width, canvas.height])).toEqual([[0, 0], [0, 0], [0, 0], [0, 0]]);
    expect(input.close).toHaveBeenCalledTimes(1);
    expect(output.close).not.toHaveBeenCalled();
  });

  it.each([false, true])("keeps encode backing through its callback, then releases it (failure=%s)", async (fail) => {
    const h = dom();
    const input = bitmap();
    const blob = new Blob(["encoded"], { type: "image/webp" });
    const task = createEffectsClient(() => null).encode(input);
    const completion = fail ? expect(task).rejects.toThrow("encode failed") : expect(task).resolves.toBe(blob);
    await h.encoding.promise;
    expect(h.canvases[0]).toMatchObject({ width: 40, height: 20 });
    expect(input.close).not.toHaveBeenCalled();
    h.finishEncode(fail ? null : blob);
    await completion;
    expect(h.canvases[0]).toMatchObject({ width: 0, height: 0 });
    expect(input.close).toHaveBeenCalledTimes(1);
  });
});

function worker() {
  const listeners: Array<(event: { data: EffectsResponse }) => void> = [];
  const sent: EffectsRequest[] = [];
  const emit = (data: EffectsResponse) => listeners.forEach(listener => listener({ data }));
  let rejectSend = false;
  let terminated = false;
  const instance = {
    terminate() { terminated = true; },
    addEventListener(type: string, listener: (event: { data: EffectsResponse }) => void) {
      if (type === "message") listeners.push(listener);
    },
    postMessage(message: EffectsRequest) {
      sent.push(message);
      if (message.type === "probe") queueMicrotask(() => emit({ type: "probe", id: message.id, supported: true }));
      else if (rejectSend) throw new Error("post failed");
      else if (message.type === "attach") queueMicrotask(() => emit({ type: "attached", id: message.id }));
    },
  };
  return {
    instance: instance as unknown as Worker, sent, emit, fail: () => { rejectSend = true; },
    terminated: () => terminated,
  };
}

describe("effects synchronous send ownership", () => {
  it("retires a failed request, closes only unposted inputs, and closes its late unclaimed reply", async () => {
    const h = worker(), client = createEffectsClient(() => h.instance);
    expect(await client.supported()).toBe(true);
    h.fail();
    const input = bitmap();
    await expect(client.bake(blur, [input])).rejects.toThrow("post failed");
    expect(input.close).toHaveBeenCalledTimes(1);
    const request = h.sent.at(-1)!;
    expect(request.type).toBe("bake");
    const late = bitmap();
    h.emit({ type: "bitmap", id: "id" in request ? request.id : -1, bitmap: late });
    expect(late.close).toHaveBeenCalledTimes(1);
    const encoded = bitmap();
    await expect(client.encode(encoded)).rejects.toThrow("post failed");
    expect(encoded.close).toHaveBeenCalledTimes(1);
  });

  it("does not resize a posted canvas from the main thread when its handle is disposed", async () => {
    const h = worker(), client = createEffectsClient(() => h.instance);
    const offscreen = { width: 30, height: 15 };
    const host = { width: 30, height: 15, transferControlToOffscreen: () => offscreen } as unknown as HTMLCanvasElement;
    const input = bitmap();
    const attached = await client.attach(host, { experience: "pixel", program: "space" }, { width: 30, height: 15, dpr: 1, bitmaps: [input] });
    attached.dispose();
    await expect(attached.done).resolves.toBeUndefined();
    expect(offscreen).toEqual({ width: 30, height: 15 });
    expect(host.width).toBe(30);
    expect(host.height).toBe(15);
    expect(input.close).not.toHaveBeenCalled();
    expect(h.sent.at(-1)?.type).toBe("dispose");
  });

  it("releases an unposted offscreen backing and inputs without resizing its DOM host", async () => {
    const h = worker(), client = createEffectsClient(() => h.instance);
    await client.supported();
    h.fail();
    const offscreen = { width: 30, height: 15 };
    const host = { width: 30, height: 15, transferControlToOffscreen: () => offscreen } as unknown as HTMLCanvasElement;
    const input = bitmap();
    await expect(client.attach(host, { experience: "pixel", program: "space" }, { width: 30, height: 15, dpr: 1, bitmaps: [input] })).rejects.toThrow("post failed");
    expect(offscreen).toEqual({ width: 0, height: 0 });
    expect([host.width, host.height]).toEqual([30, 15]);
    expect(input.close).toHaveBeenCalledTimes(1);
  });
});

describe("effects worker idle end", () => {
  afterEach(() => vi.useRealTimers());

  it("ends the worker once idle with no canvas attached, and starts a new one on demand", async () => {
    vi.useFakeTimers();
    const made: Array<ReturnType<typeof worker>> = [];
    const client = createEffectsClient(() => {
      const h = worker();
      made.push(h);
      return h.instance;
    });
    const host = () => ({ width: 30, height: 15, transferControlToOffscreen: () => ({ width: 30, height: 15 }) }) as unknown as HTMLCanvasElement;
    const ref = { experience: "pixel", program: "space" } as const;
    const input = { width: 30, height: 15, dpr: 1 };
    const attached = await client.attach(host(), ref, input);
    vi.advanceTimersByTime(WORKER_IDLE_MS * 2);
    expect(made[0].terminated()).toBe(false);
    attached.dispose();
    vi.advanceTimersByTime(WORKER_IDLE_MS - 1);
    expect(made[0].terminated()).toBe(false);
    vi.advanceTimersByTime(1);
    expect(made[0].terminated()).toBe(true);
    const again = await client.attach(host(), ref, input);
    expect(made).toHaveLength(2);
    expect(made[1].sent.at(-1)?.type).toBe("attach");
    again.dispose();
    again.dispose();
    expect(made[1].sent.filter(message => message.type === "dispose")).toHaveLength(1);
  });
});
