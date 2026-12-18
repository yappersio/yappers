import { afterEach, describe, expect, it, vi } from "vitest";

import { INLINE_ATTACHMENT_MAX_BYTES } from "./inlineAttachmentPreview";
import {
  cachedVideoPoster,
  clearVideoPosterCache,
  drawSenderPoster,
  drawSenderPosterFromSource,
  SENDER_POSTER_MAX_SOURCE_BYTES,
  takeVideoPoster,
  VIDEO_POSTER_CACHE_MAX_ENTRIES,
  videoPosterEligible,
} from "./videoPoster";

interface FakeCanvas {
  width: number;
  height: number;
  getContext(kind: string): { drawImage(...args: unknown[]): void } | null;
  toBlob(callback: (blob: Blob | null) => void, type?: string, quality?: number): void;
}

interface FakeVideo {
  duration: number;
  videoWidth: number;
  videoHeight: number;
  currentTime: number;
  addEventListener(type: string, listener: () => void, options?: unknown): void;
  removeAttribute(name: string): void;
  load(): void;
  pause(): void;
  src: string;
}

function fakeDom(delayMs = 0, onBlob?: () => void) {
  const canvases: FakeCanvas[] = [];
  const videos: FakeVideo[] = [];
  const createElement = (tag: string) => {
    if (tag === "video") {
      const listeners = new Map<string, Set<() => void>>();
      const emit = (type: string) => {
        for (const listener of [...(listeners.get(type) ?? [])]) listener();
      };
      let source = "";
      let time = 0;
      const video: FakeVideo = {
        duration: 10,
        videoWidth: 640,
        videoHeight: 360,
        get currentTime() { return time; },
        set currentTime(value: number) {
          time = value;
          if (delayMs > 0) window.setTimeout(() => emit("seeked"), delayMs);
          else queueMicrotask(() => emit("seeked"));
        },
        addEventListener(type, listener) {
          let set = listeners.get(type);
          if (set === undefined) {
            set = new Set();
            listeners.set(type, set);
          }
          set.add(listener);
        },
        removeAttribute() { source = ""; },
        load() {},
        pause() {},
        get src() { return source; },
        set src(value: string) {
          source = value;
          queueMicrotask(() => emit("loadedmetadata"));
        },
      };
      videos.push(video);
      return video;
    }
    if (tag === "canvas") {
      const canvas: FakeCanvas = {
        width: 0,
        height: 0,
        getContext: () => ({ drawImage() {} }),
        toBlob: (callback, type) => {
          onBlob?.();
          callback(new Blob([new Uint8Array(8)], { type: type ?? "image/jpeg" }));
        },
      };
      canvases.push(canvas);
      return canvas;
    }
    throw new Error(`unexpected element ${tag}`);
  };
  vi.stubGlobal("document", { createElement });
  vi.stubGlobal("window", { setTimeout, clearTimeout, setInterval, clearInterval });
  return { canvases, videos };
}

describe("videoPosterEligible", () => {
  it("draws a poster only for a video already here and inside the inline budget", () => {
    expect(videoPosterEligible({ sizeBytes: 1_000 }, true)).toBe(true);
    expect(videoPosterEligible({ sizeBytes: 1_000 }, false)).toBe(false);
    expect(videoPosterEligible({ sizeBytes: INLINE_ATTACHMENT_MAX_BYTES + 1 }, true)).toBe(false);
    expect(videoPosterEligible({ sizeBytes: SENDER_POSTER_MAX_SOURCE_BYTES + 1 }, true)).toBe(false);
    expect(videoPosterEligible({ sizeBytes: 0 }, true)).toBe(false);
  });
});

describe("drawSenderPoster bounds and cleanup", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it("caps the source at 16 MiB and returns no poster before reading it", async () => {
    const { canvases } = fakeDom();
    const create = vi.fn(() => "blob:poster");
    vi.stubGlobal("URL", { createObjectURL: create, revokeObjectURL: vi.fn() });
    expect(SENDER_POSTER_MAX_SOURCE_BYTES).toBe(16 * 1024 * 1024);
    expect(await drawSenderPoster(new ArrayBuffer(SENDER_POSTER_MAX_SOURCE_BYTES + 1), "long.mp4", "video/mp4")).toBeNull();
    expect(create).not.toHaveBeenCalled();
    expect(canvases).toEqual([]);
  });

  it("releases the canvas after encoding", async () => {
    const { canvases } = fakeDom();
    vi.stubGlobal("URL", { createObjectURL: () => "blob:poster", revokeObjectURL: vi.fn() });
    await expect(drawSenderPoster(new ArrayBuffer(8), "clip.mp4", "video/mp4")).resolves.toBeInstanceOf(Uint8Array);
    expect(canvases.length).toBe(1);
    expect(canvases[0]!.width).toBe(0);
    expect(canvases[0]!.height).toBe(0);
  });

  it("queues each source read with its decode so concurrent posters hold one source at a time", async () => {
    fakeDom(20);
    vi.stubGlobal("URL", { createObjectURL: () => "blob:poster", revokeObjectURL: vi.fn() });
    const events: string[] = [];
    const read = (name: string) => async () => {
      events.push(`read:${name}`);
      return new ArrayBuffer(8);
    };
    const first = drawSenderPosterFromSource(read("a"), "a.mp4", "video/mp4");
    const second = drawSenderPosterFromSource(read("b"), "b.mp4", "video/mp4");
    await new Promise((resolve) => setTimeout(resolve, 5));
    expect(events).toEqual(["read:a"]);
    await Promise.all([first, second]);
    expect(events).toEqual(["read:a", "read:b"]);
  });

  it("cancels a source-and-decode when its lifetime ends mid-decode and releases its resources", async () => {
    const { canvases } = fakeDom(25);
    const revoke = vi.fn();
    vi.stubGlobal("URL", { createObjectURL: () => "blob:pending", revokeObjectURL: revoke });
    let live = true;
    const read = vi.fn(async () => new ArrayBuffer(8));
    const pending = drawSenderPosterFromSource(read, "clip.mp4", "video/mp4", () => live);
    await new Promise((resolve) => setTimeout(resolve, 5));
    live = false;
    await expect(pending).resolves.toBeNull();
    expect(read).toHaveBeenCalledTimes(1);
    expect(revoke).toHaveBeenCalledWith("blob:pending");
    expect(canvases.every((canvas) => canvas.width === 0 && canvas.height === 0)).toBe(true);
  });

  it("drops an encoded poster when its lifetime ended during encoding and releases the canvas", async () => {
    let live = true;
    const { canvases } = fakeDom(0, () => { live = false; });
    vi.stubGlobal("URL", { createObjectURL: () => "blob:poster", revokeObjectURL: vi.fn() });
    const read = vi.fn(async () => new ArrayBuffer(8));
    await expect(drawSenderPosterFromSource(read, "clip.mp4", "video/mp4", () => live)).resolves.toBeNull();
    expect(canvases.length).toBe(1);
    expect(canvases[0]!.width).toBe(0);
    expect(canvases[0]!.height).toBe(0);
  });

  it("passes a selection-gone read refusal to the outgoing poster loop", async () => {
    fakeDom();
    vi.stubGlobal("URL", { createObjectURL: () => "blob:poster", revokeObjectURL: vi.fn() });
    await expect(drawSenderPosterFromSource(
      async () => { throw { code: "space_attachment_selection_expired" }; },
      "clip.mp4",
      "video/mp4",
    )).rejects.toMatchObject({ code: "space_attachment_selection_expired" });
  });

  it("runs one poster extraction at a time", async () => {
    fakeDom(2);
    let created = 0;
    vi.stubGlobal("URL", {
      createObjectURL: () => `blob:poster-${(created += 1)}`,
      revokeObjectURL: vi.fn(),
    });
    const first = drawSenderPoster(new ArrayBuffer(8), "one.mp4", "video/mp4");
    const second = drawSenderPoster(new ArrayBuffer(8), "two.mp4", "video/mp4");
    await Promise.resolve();
    expect(created).toBe(1);
    await Promise.all([first, second]);
    expect(created).toBe(2);
  });

  it("bounds the poster cache by entry count and drops the least recently used blob", async () => {
    clearVideoPosterCache();
    fakeDom();
    let created = 0;
    vi.stubGlobal("URL", {
      createObjectURL: () => `blob:poster-${(created += 1)}`,
      revokeObjectURL: vi.fn(),
    });
    const source = {
      fileName: "clip.mp4",
      mediaType: "video/mp4",
      sizeBytes: 8,
      load: async () => new ArrayBuffer(8),
    };
    for (let index = 0; index <= VIDEO_POSTER_CACHE_MAX_ENTRIES; index += 1) {
      await takeVideoPoster(`poster-${index}`, source, () => true);
    }
    expect(cachedVideoPoster("poster-0")).toBeUndefined();
    expect(cachedVideoPoster(`poster-${VIDEO_POSTER_CACHE_MAX_ENTRIES}`)).toBeDefined();
  });
});
