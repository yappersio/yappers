import { afterEach, describe, expect, it, vi } from "vitest";

import { createEmojiCatalogCache } from "../../features/composer/emojiCatalog";
import type { EmojiCatalog } from "../../features/composer/emojiCatalog";
import { createEmojiGraphicsCache, type EmojiGraphic } from "./emojiGraphics";
import { loadEmojiDataWorker, type EmojiDataWorker } from "./emojiDataWorker";

class ControlledWorker implements EmojiDataWorker {
  onmessage: Worker["onmessage"] = null;
  onerror: Worker["onerror"] = null;
  onmessageerror: Worker["onmessageerror"] = null;
  terminate = vi.fn();
  message(value: unknown) { this.onmessage?.call(this as unknown as Worker, { data: value } as MessageEvent); }
  error(message: string) {
    const preventDefault = vi.fn();
    this.onerror?.call(this as unknown as Worker, { message, preventDefault } as unknown as ErrorEvent);
    return preventDefault;
  }
  messageError() { this.onmessageerror?.call(this as unknown as Worker, {} as MessageEvent); }
}

afterEach(() => { vi.useRealTimers(); });

function expectReleased(worker: ControlledWorker) {
  expect(worker.terminate).toHaveBeenCalledTimes(1);
  expect(worker.onmessage).toBeNull();
  expect(worker.onerror).toBeNull();
  expect(worker.onmessageerror).toBeNull();
}

describe("fresh local emoji data workers", () => {
  it("retains cloned maps and releases the worker exactly once after success", async () => {
    vi.useFakeTimers();
    const worker = new ControlledWorker();
    const value = new Map([["glyph", { body: "<path/>", width: 36, height: 36 }]]);
    const pending = loadEmojiDataWorker(() => worker);
    const lateError = worker.onerror;
    worker.message({ ok: true, value });
    expect(await pending).toBe(value);
    lateError?.call(worker as unknown as Worker, { message: "late", preventDefault: vi.fn() } as unknown as ErrorEvent);
    vi.runAllTimers();
    expectReleased(worker);
  });

  it("releases the worker after a reported dataset construction failure", async () => {
    const worker = new ControlledWorker();
    const pending = loadEmojiDataWorker(() => worker);
    const assertion = expect(pending).rejects.toThrow("bad local dataset");
    worker.message({ ok: false, error: "bad local dataset" });
    await assertion;
    expectReleased(worker);
  });

  it("handles import and message-clone failures without a leaked worker or uncaught page error", async () => {
    for (const kind of ["import", "clone"]) {
      const worker = new ControlledWorker();
      const pending = loadEmojiDataWorker(() => worker);
      const assertion = expect(pending).rejects.toThrow(kind === "import" ? "failed dependency" : "emoji_data_worker_message_unavailable");
      if (kind === "import") expect(worker.error("failed dependency")).toHaveBeenCalledOnce();
      else worker.messageError();
      await assertion;
      expectReleased(worker);
    }
  });

  it("bounds a silent worker and handles a constructor rejection", async () => {
    vi.useFakeTimers();
    const worker = new ControlledWorker();
    const pending = loadEmojiDataWorker(() => worker, 500);
    const assertion = expect(pending).rejects.toThrow("emoji_data_worker_timeout");
    await vi.advanceTimersByTimeAsync(500);
    await assertion;
    expectReleased(worker);
    await expect(loadEmojiDataWorker(() => { throw new Error("worker unavailable"); })).rejects.toThrow("worker unavailable");
    expect(vi.getTimerCount()).toBe(0);
  });

  it("shares an in-flight catalog attempt and starts a fresh realm on explicit retry", async () => {
    const workers: ControlledWorker[] = [];
    const create = vi.fn(() => { const worker = new ControlledWorker(); workers.push(worker); return worker; });
    const cache = createEmojiCatalogCache(() => loadEmojiDataWorker<EmojiCatalog>(create));
    expect(create).not.toHaveBeenCalled();
    const first = cache.load();
    expect(cache.load()).toBe(first);
    const rejected = expect(first).rejects.toThrow("first realm import failure");
    await Promise.resolve();
    workers[0].error("first realm import failure");
    await rejected;
    expect(cache.store.getState().phase).toBe("failed");
    const retry = cache.load();
    await Promise.resolve();
    const catalog = { byChar: new Map([["x", { char: "x" }]]) } as unknown as EmojiCatalog;
    workers[1].message({ ok: true, value: catalog });
    expect(await retry).toBe(catalog);
    expect(cache.store.getState().phase).toBe("ready");
    expect(await cache.load()).toBe(catalog);
    expect(create).toHaveBeenCalledTimes(2);
    workers.forEach(expectReleased);
  });

  it("clears failed graphics attempts including constructor errors and retains a successful retry", async () => {
    const worker = new ControlledWorker();
    const create = vi.fn<() => EmojiDataWorker>()
      .mockImplementationOnce(() => { throw new Error("blocked local worker"); }).mockReturnValue(worker);
    const cache = createEmojiGraphicsCache(() => loadEmojiDataWorker<ReadonlyMap<string, EmojiGraphic>>(create));
    await expect(cache.load()).rejects.toThrow("blocked local worker");
    expect(cache.store.getState().phase).toBe("failed");
    const retry = cache.load();
    expect(cache.load()).toBe(retry);
    await Promise.resolve();
    const value = new Map([["1F44D", { body: "<path/>", width: 36, height: 36 }]]);
    worker.message({ ok: true, value });
    expect(await retry).toBe(value);
    expect(await cache.load()).toBe(value);
    expect(cache.store.getState().phase).toBe("ready");
    expect(create).toHaveBeenCalledTimes(2);
    expectReleased(worker);
  });
});
