import { describe, expect, it, vi } from "vitest";

import { createJumpRunner, type JumpNotice } from "./jumpRunner";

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
  const runs: ReturnType<typeof deferred<JumpNotice | null>>[] = [];
  const run = vi.fn(() => {
    const pending = deferred<JumpNotice | null>();
    runs.push(pending);
    return pending.promise;
  });
  const deliver = vi.fn<(notice: JumpNotice, again: () => void) => void>();
  const runner = createJumpRunner({ run, deliver });
  return { runner, run, runs, deliver };
}

describe("a jump that lands", () => {
  it("is busy while it runs, then says nothing", async () => {
    const { runner, run, runs, deliver } = setup();
    runner.attach();
    runner.press();
    expect(runner.store.getState().busy).toBe(true);
    expect(run).toHaveBeenCalledTimes(1);
    runs[0]!.resolve(null);
    await flush();
    expect(runner.store.getState().busy).toBe(false);
    expect(deliver).not.toHaveBeenCalled();
  });
});

describe("a jump that did not land", () => {
  it("delivers the notice, with a way to try once more", async () => {
    const { runner, run, runs, deliver } = setup();
    runner.attach();
    runner.press();
    runs[0]!.resolve({ kind: "further" });
    await flush();
    expect(deliver).toHaveBeenCalledTimes(1);
    expect(deliver.mock.calls[0]![0]).toEqual({ kind: "further" });
    expect(runner.store.getState().busy).toBe(false);

    deliver.mock.calls[0]![1]();
    expect(run).toHaveBeenCalledTimes(2);
    expect(runner.store.getState().busy).toBe(true);
    runs[1]!.resolve(null);
    await flush();
    expect(runner.store.getState().busy).toBe(false);
    expect(deliver).toHaveBeenCalledTimes(1);
  });

  it("counts a jump that throws as failed", async () => {
    const { runner, runs, deliver } = setup();
    runner.attach();
    runner.press();
    runs[0]!.reject(new Error("boom"));
    await flush();
    expect(deliver).toHaveBeenCalledTimes(1);
    expect(deliver.mock.calls[0]![0]).toEqual({ kind: "failed" });
    expect(runner.store.getState().busy).toBe(false);
  });

  it("delivers a missing message as missing", async () => {
    const { runner, runs, deliver } = setup();
    runner.attach();
    runner.press();
    runs[0]!.resolve({ kind: "missing" });
    await flush();
    expect(deliver.mock.calls[0]![0]).toEqual({ kind: "missing" });
  });
});

describe("pressing more than once", () => {
  it("does nothing while a jump is under way", async () => {
    const { runner, run, runs } = setup();
    runner.attach();
    runner.press();
    runner.press();
    runner.press();
    expect(run).toHaveBeenCalledTimes(1);
    runs[0]!.resolve(null);
    await flush();
    runner.press();
    expect(run).toHaveBeenCalledTimes(2);
  });

  it("does nothing while the quote is not on the screen", () => {
    const { runner, run } = setup();
    runner.press();
    expect(run).not.toHaveBeenCalled();
    expect(runner.store.getState().busy).toBe(false);
  });
});

describe("a quote that leaves the screen", () => {
  it("hears nothing from a jump that ends afterwards", async () => {
    const { runner, runs, deliver } = setup();
    const stop = runner.attach();
    runner.press();
    stop();
    expect(runner.store.getState().busy).toBe(false);
    runs[0]!.resolve({ kind: "missing" });
    await flush();
    expect(deliver).not.toHaveBeenCalled();
    expect(runner.store.getState().busy).toBe(false);
  });

  it("cannot be asked to try again once it is gone", async () => {
    const { runner, run, runs, deliver } = setup();
    const stop = runner.attach();
    runner.press();
    runs[0]!.resolve({ kind: "failed" });
    await flush();
    const again = deliver.mock.calls[0]![1];
    stop();
    again();
    expect(run).toHaveBeenCalledTimes(1);
  });

  it("stays quiet through the double mount of a development build, and still jumps", async () => {
    const { runner, runs, deliver } = setup();
    const first = runner.attach();
    first();
    runner.attach();
    runner.press();
    runs[0]!.resolve({ kind: "further" });
    await flush();
    expect(deliver).toHaveBeenCalledTimes(1);
  });

  it("is not stopped by the stop of an earlier mount once it is on the screen again", async () => {
    const { runner, run, runs, deliver } = setup();
    const first = runner.attach();
    runner.attach();
    first();
    runner.press();
    expect(run).toHaveBeenCalledTimes(1);
    runs[0]!.resolve({ kind: "missing" });
    await flush();
    expect(deliver).toHaveBeenCalledTimes(1);
  });

  it("does not let a jump of an earlier mount deliver to the next", async () => {
    const { runner, runs, deliver } = setup();
    const stop = runner.attach();
    runner.press();
    stop();
    runner.attach();
    runs[0]!.resolve({ kind: "missing" });
    await flush();
    expect(deliver).not.toHaveBeenCalled();
    expect(runner.store.getState().busy).toBe(false);
  });
});
