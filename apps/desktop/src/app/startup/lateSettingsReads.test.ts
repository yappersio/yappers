import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { rereadFailed } from "./lateSettingsReads";

beforeEach(() => { vi.useFakeTimers(); });
afterEach(() => { vi.useRealTimers(); });

describe("settings that could not be read before the account opened", () => {
  it("are read again until they answer, and never once they did", () => {
    let failing = 2;
    const read = vi.fn(async () => { failing -= 1; });
    const fine = vi.fn(async () => undefined);
    rereadFailed([{ failed: () => failing > 0, read }, { failed: () => false, read: fine }]);
    vi.advanceTimersByTime(60_000);
    expect(read).toHaveBeenCalledTimes(2);
    expect(fine).not.toHaveBeenCalled();
  });

  it("stop with the account", () => {
    const read = vi.fn(async () => undefined);
    rereadFailed([{ failed: () => true, read }])();
    vi.advanceTimersByTime(60_000);
    expect(read).not.toHaveBeenCalled();
  });
});
