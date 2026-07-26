import { describe, expect, it, vi } from "vitest";

import { settleManagedBackgroundImport } from "./managedBackgroundImportHandoff";

describe("settleManagedBackgroundImport", () => {
  it("releases once without writing stale state after a delayed commit", async () => {
    let generation = 1;
    let resolveCommit: ((committed: boolean) => void) | undefined;
    const commit = new Promise<boolean>((resolve) => {
      resolveCommit = resolve;
    });
    const onUncommitted = vi.fn();
    const release = vi.fn(async () => undefined);

    const settling = settleManagedBackgroundImport({
      requestGeneration: 1,
      currentGeneration: () => generation,
      ownsSession: () => false,
      commit: () => commit,
      release,
      onUncommitted,
    });
    generation = 2;
    resolveCommit?.(false);
    await settling;

    expect(onUncommitted).not.toHaveBeenCalled();
    expect(release).toHaveBeenCalledTimes(1);
  });
});
