import { describe, expect, it, vi } from "vitest";
import { createResourceLoader } from "./resourceLoader";

function deferred<Value>() {
  let resolve!: (value: Value) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<Value>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

describe("resource readiness cache", () => {
  it("shares pending work and retains successful work", async () => {
    const work = deferred<string>();
    const load = vi.fn(() => work.promise);
    const loader = createResourceLoader(load);
    const first = loader.ensure("sky");
    expect(loader.ensure("sky")).toBe(first);
    expect(loader.isReady("sky")).toBe(false);
    work.resolve("styled");
    await expect(first).resolves.toBe("styled");
    expect(loader.isReady("sky")).toBe(true);
    expect(loader.ensure("sky")).toBe(first);
    expect(load).toHaveBeenCalledTimes(1);
  });

  it("evicts a rejection so the same target can retry", async () => {
    const load = vi.fn().mockRejectedValueOnce(new Error("offline")).mockResolvedValue("ready");
    const loader = createResourceLoader<string, string>(load);
    await expect(loader.ensure("pixel")).rejects.toThrow("offline");
    expect(loader.isReady("pixel")).toBe(false);
    await expect(loader.ensure("pixel")).resolves.toBe("ready");
    expect(loader.isReady("pixel")).toBe(true);
    expect(load).toHaveBeenCalledTimes(2);
  });

  it("requires every essential resource before publishing readiness", async () => {
    const css = deferred<void>(), layout = deferred<void>();
    const loader = createResourceLoader(() => Promise.all([css.promise, layout.promise]));
    const work = loader.ensure("horizon");
    layout.resolve();
    await Promise.resolve();
    expect(loader.isReady("horizon")).toBe(false);
    css.resolve();
    await work;
    expect(loader.isReady("horizon")).toBe(true);
  });

  it("keeps different targets independent and catches a synchronous loader failure", async () => {
    const sky = deferred<void>();
    const loader = createResourceLoader<string, void>((id) => {
      if (id === "sky") return sky.promise;
      throw new Error("missing module");
    });
    const waiting = loader.ensure("sky");
    await expect(loader.ensure("night")).rejects.toThrow("missing module");
    expect(loader.isReady("sky")).toBe(false);
    sky.resolve();
    await waiting;
    expect(loader.isReady("sky")).toBe(true);
    expect(loader.isReady("night")).toBe(false);
  });
});
