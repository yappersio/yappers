import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import { holdRecoveryWordsCapture } from "./recoveryWordsCapture";

describe("the recovery words' capture exclusion", () => {
  beforeEach(() => {
    invoke.mockReset();
    invoke.mockResolvedValue(undefined);
  });

  it("asks the host to cover the window while the words show and to uncover it after", () => {
    const release = holdRecoveryWordsCapture();
    expect(invoke).toHaveBeenLastCalledWith("recovery_words_capture", { shown: true });
    release();
    expect(invoke).toHaveBeenLastCalledWith("recovery_words_capture", { shown: false });
    expect(invoke).toHaveBeenCalledTimes(2);
  });

  it("keeps the window covered until the last view showing the words is gone", () => {
    const first = holdRecoveryWordsCapture();
    const second = holdRecoveryWordsCapture();
    first();
    expect(invoke).toHaveBeenCalledTimes(1);
    second();
    expect(invoke).toHaveBeenLastCalledWith("recovery_words_capture", { shown: false });
    expect(invoke).toHaveBeenCalledTimes(2);
  });

  it("releases once, however often the release runs", () => {
    const first = holdRecoveryWordsCapture();
    const second = holdRecoveryWordsCapture();
    first();
    first();
    expect(invoke).toHaveBeenCalledTimes(1);
    second();
    expect(invoke).toHaveBeenCalledTimes(2);
  });

  it("is quiet where there is no host (preview, tests)", async () => {
    invoke.mockRejectedValue(new Error("no native side"));
    const release = holdRecoveryWordsCapture();
    release();
    await Promise.resolve();
    expect(invoke).toHaveBeenCalledTimes(2);
  });
});
