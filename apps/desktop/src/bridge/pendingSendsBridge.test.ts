import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { isSendRequestId, listPendingSends, newSendRequestId, putPendingSend } from "./pendingSendsBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const REQUEST = "0123456789abcdef0123456789abcdef";

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("the pending sends bridge (FE-02)", () => {
  it("keeps a failed seal visible for recovery alongside readable rows", async () => {
    const failed = { requestId: REQUEST, intent: "", state: "failed", errorCode: "send_unreadable", createdAtMs: 5 };
    const readable = { ...failed, requestId: "a".repeat(32), intent: "{}", state: "queued", errorCode: null };
    vi.mocked(invoke).mockResolvedValue([failed, readable]);
    expect(await listPendingSends()).toEqual([failed, readable]);
  });
  it("makes request ids the native side takes, and refuses others before invoking", async () => {
    const id = newSendRequestId();
    expect(isSendRequestId(id)).toBe(true);
    expect(newSendRequestId()).not.toBe(id);
    for (const bad of ["", "ABCDEF0123456789abcdef0123456789", "0".repeat(32), REQUEST.slice(1)]) {
      await expect(putPendingSend(bad, "{}")).rejects.toThrow("requestId is invalid");
    }
    expect(invoke).not.toHaveBeenCalled();
    vi.mocked(invoke).mockResolvedValue(null);
    await putPendingSend(REQUEST, "{\"v\":1}");
    expect(invoke).toHaveBeenCalledWith("pending_sends_put", { requestId: REQUEST, intent: "{\"v\":1}" });
  });

  it("reads the kept rows in order and refuses a malformed one", async () => {
    const row = { requestId: REQUEST, intent: "{}", state: "failed", errorCode: "x", createdAtMs: 5 };
    vi.mocked(invoke).mockResolvedValue([row, { ...row, state: "queued", errorCode: null }]);
    expect(await listPendingSends()).toEqual([row, { ...row, state: "queued", errorCode: null }]);
    vi.mocked(invoke).mockResolvedValue([{ ...row, state: "sent" }]);
    await expect(listPendingSends()).rejects.toThrow("Pending send state is invalid");
    vi.mocked(invoke).mockResolvedValue([{ ...row, extra: true }]);
    await expect(listPendingSends()).rejects.toThrow("Pending send shape is invalid");
  });
});
