import { describe, expect, it, vi } from "vitest";

import { COPIED_MS, createCodeCopier } from "./codeCopy";

/** A promise the test settles when it chooses. */
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((yes, no) => {
    resolve = yes;
    reject = no;
  });
  return { promise, resolve, reject };
}

const flush = () => new Promise((resolve) => setTimeout(resolve, 0));

function setup() {
  const writes: { text: string; pending: ReturnType<typeof deferred<void>> }[] = [];
  const timers: { ms: number; callback: () => void; cancelled: boolean }[] = [];
  const write = vi.fn((text: string) => {
    const pending = deferred<void>();
    writes.push({ text, pending });
    return pending.promise;
  });
  const copied = vi.fn();
  const failed = vi.fn();
  const wait = vi.fn((callback: () => void, ms: number) => {
    const timer = { ms, callback, cancelled: false };
    timers.push(timer);
    return () => {
      timer.cancelled = true;
    };
  });
  const copier = createCodeCopier({ write, copied, failed, wait });
  /** Runs every timer still waiting. */
  const elapse = () => {
    for (const timer of timers) if (!timer.cancelled) timer.callback();
  };
  return { copier, write, writes, copied, failed, timers, elapse };
}

describe("copying a code block", () => {
  it("writes the code, tells the reader, and says Copied for a moment", async () => {
    const { copier, write, writes, copied, timers, elapse } = setup();
    copier.attach();
    copier.copy("let x = 1;");
    expect(write).toHaveBeenCalledWith("let x = 1;");
    expect(copier.store.getState().copied).toBe(false);
    writes[0]!.pending.resolve();
    await flush();
    expect(copied).toHaveBeenCalledTimes(1);
    expect(copier.store.getState().copied).toBe(true);
    expect(timers.map((timer) => timer.ms)).toEqual([COPIED_MS]);
    elapse();
    expect(copier.store.getState().copied).toBe(false);
  });

  it("tells the reader when the clipboard refuses, and shows no Copied", async () => {
    const { copier, writes, copied, failed, timers } = setup();
    copier.attach();
    copier.copy("code");
    writes[0]!.pending.reject(new DOMException("denied", "NotAllowedError"));
    await flush();
    expect(failed).toHaveBeenCalledTimes(1);
    expect(copied).not.toHaveBeenCalled();
    expect(copier.store.getState().copied).toBe(false);
    expect(timers).toHaveLength(0);
  });

  it("counts a missing clipboard, which throws where it is called, as a refusal", async () => {
    const failed = vi.fn();
    const copier = createCodeCopier({
      write: () => {
        throw new TypeError("navigator.clipboard is undefined");
      },
      copied: vi.fn(),
      failed,
      wait: () => () => undefined,
    });
    copier.attach();
    copier.copy("code");
    await flush();
    expect(failed).toHaveBeenCalledTimes(1);
    expect(copier.store.getState().copied).toBe(false);
  });

  it("starts the moment over on a second press, so Copied never ends early", async () => {
    const { copier, writes, timers } = setup();
    copier.attach();
    copier.copy("a");
    writes[0]!.pending.resolve();
    await flush();
    copier.copy("a");
    writes[1]!.pending.resolve();
    await flush();
    expect(timers).toHaveLength(2);
    expect(timers[0]!.cancelled).toBe(true);
    expect(timers[1]!.cancelled).toBe(false);
    expect(copier.store.getState().copied).toBe(true);
    // The first moment was cancelled, so only the second one ends it.
    timers[1]!.callback();
    expect(copier.store.getState().copied).toBe(false);
  });

  it("keeps Copied while a second press is still writing, and moves on if that one fails", async () => {
    const { copier, writes, failed } = setup();
    copier.attach();
    copier.copy("a");
    writes[0]!.pending.resolve();
    await flush();
    copier.copy("a");
    writes[1]!.pending.reject(new Error("full"));
    await flush();
    expect(failed).toHaveBeenCalledTimes(1);
    expect(copier.store.getState().copied).toBe(true);
  });
});

describe("a block that leaves the screen", () => {
  it("holds no timer and shows no Copied afterwards", async () => {
    const { copier, writes, timers } = setup();
    const stop = copier.attach();
    copier.copy("a");
    writes[0]!.pending.resolve();
    await flush();
    expect(copier.store.getState().copied).toBe(true);
    stop();
    expect(copier.store.getState().copied).toBe(false);
    expect(timers[0]!.cancelled).toBe(true);
  });

  it("shows nothing of a write that lands late, but still tells the reader", async () => {
    const { copier, writes, copied, timers } = setup();
    const stop = copier.attach();
    copier.copy("a");
    stop();
    writes[0]!.pending.resolve();
    await flush();
    expect(copied).toHaveBeenCalledTimes(1);
    expect(copier.store.getState().copied).toBe(false);
    expect(timers).toHaveLength(0);
  });

  it("still tells the reader that a write failed after the block left", async () => {
    const { copier, writes, failed } = setup();
    const stop = copier.attach();
    copier.copy("a");
    stop();
    writes[0]!.pending.reject(new Error("denied"));
    await flush();
    expect(failed).toHaveBeenCalledTimes(1);
  });

  it("copes with the double mount of a development build", async () => {
    const { copier, writes, timers } = setup();
    const first = copier.attach();
    first();
    copier.attach();
    copier.copy("a");
    writes[0]!.pending.resolve();
    await flush();
    expect(copier.store.getState().copied).toBe(true);
    expect(timers).toHaveLength(1);
  });

  it("is not stopped by the stop of an earlier mount", async () => {
    const { copier, writes } = setup();
    const first = copier.attach();
    copier.attach();
    first();
    copier.copy("a");
    writes[0]!.pending.resolve();
    await flush();
    expect(copier.store.getState().copied).toBe(true);
  });

  it("drops the write of an earlier mount when the block came back before it landed", async () => {
    const { copier, writes, copied } = setup();
    const stop = copier.attach();
    copier.copy("a");
    stop();
    copier.attach();
    writes[0]!.pending.resolve();
    await flush();
    expect(copied).toHaveBeenCalledTimes(1);
    expect(copier.store.getState().copied).toBe(false);
  });
});
