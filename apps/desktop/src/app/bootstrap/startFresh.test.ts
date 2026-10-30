import { expect, it, vi } from "vitest";
import { restartWithInboxCleanup } from "./startFresh";
it.each(["rejects", "hangs"])("Start fresh restarts even when cleanup %s", async (kind) => {
  const discard = vi.fn(() =>
    kind === "rejects"
      ? Promise.reject(new Error("broken IndexedDB"))
      : new Promise<void>(() => {}),
  );
  const restart = vi.fn(async () => {});
  await restartWithInboxCleanup(restart, discard);
  expect(restart).toHaveBeenCalledTimes(1);
  expect(discard).toHaveBeenCalledTimes(1);
});
