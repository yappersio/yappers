import { describe, expect, it, vi } from "vitest";

import { runOnce } from "./singleFlight";

/** A task that ends when the test says so. */
function heldTask() {
  let release: () => void = () => undefined;
  const task = vi.fn(
    () =>
      new Promise<void>((resolve) => {
        release = resolve;
      }),
  );
  return { task, release: () => release() };
}

describe("runOnce", () => {
  it("runs the task once for a double press, and lets a later press in", async () => {
    const running = { current: false };
    const { task, release } = heldTask();
    const first = runOnce(running, task);
    const second = runOnce(running, task);
    const third = runOnce(running, task);
    expect(task).toHaveBeenCalledTimes(1);
    expect(running.current).toBe(true);
    // The presses that did nothing are done at once; the first is still going.
    await second;
    await third;
    expect(running.current).toBe(true);
    release();
    await first;
    expect(running.current).toBe(false);
    const later = runOnce(running, task);
    expect(task).toHaveBeenCalledTimes(2);
    release();
    await later;
  });

  it("lets the next press in when the task fails, and passes the failure on", async () => {
    const running = { current: false };
    const failing = vi.fn(async () => {
      throw new Error("dialog failed");
    });
    await expect(runOnce(running, failing)).rejects.toThrow("dialog failed");
    expect(running.current).toBe(false);
    await expect(runOnce(running, failing)).rejects.toThrow("dialog failed");
    expect(failing).toHaveBeenCalledTimes(2);
  });

  it("keeps separate flags apart: Copy running does not stop Save", async () => {
    const copying = { current: false };
    const saving = { current: false };
    const copy = heldTask();
    const save = heldTask();
    const copyRun = runOnce(copying, copy.task);
    const saveRun = runOnce(saving, save.task);
    expect(copy.task).toHaveBeenCalledTimes(1);
    expect(save.task).toHaveBeenCalledTimes(1);
    copy.release();
    save.release();
    await Promise.all([copyRun, saveRun]);
  });
});
