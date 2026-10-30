import { vi } from "vitest";

/** Lets queued promise work finish: one macrotask, fake or real, after the pending microtasks. */
export const settle = (): Promise<unknown> => vi.isFakeTimers()
  ? vi.advanceTimersByTimeAsync(0) : new Promise(resolve => setTimeout(resolve, 0));
