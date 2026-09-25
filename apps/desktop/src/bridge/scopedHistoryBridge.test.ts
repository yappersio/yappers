import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { scopedHistoryPolicy, scopedSetHistoryPolicy } from "./scopedHistoryBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const SPACE_ID = "1".repeat(64);
const OPERATION_ID = "2".repeat(64);

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("scopedHistoryPolicy", () => {
  it.each(["all_retained", "from_grant"] as const)(
    "accepts policy %s",
    async (policy) => {
      vi.mocked(invoke).mockResolvedValue({ policy });
      const response = await scopedHistoryPolicy(SPACE_ID);
      expect(invoke).toHaveBeenCalledWith("scoped_history_policy", { spaceId: SPACE_ID });
      expect(response).toEqual({ policy });
    },
  );

  it("pre-validates spaceId before invoking", async () => {
    await expect(scopedHistoryPolicy("short")).rejects.toThrow("spaceId is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("rejects an unrecognised policy string", async () => {
    vi.mocked(invoke).mockResolvedValue({ policy: "retained_forever" });
    await expect(scopedHistoryPolicy(SPACE_ID)).rejects.toThrow();
  });

  it("rejects a response carrying an extra key", async () => {
    vi.mocked(invoke).mockResolvedValue({ policy: "all_retained", extra: true });
    await expect(scopedHistoryPolicy(SPACE_ID)).rejects.toThrow();
  });
});

describe("scopedSetHistoryPolicy", () => {
  it("passes the policy through and returns the operation response", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    const response = await scopedSetHistoryPolicy(SPACE_ID, "from_grant");
    expect(invoke).toHaveBeenCalledWith("scoped_set_history_policy", {
      spaceId: SPACE_ID,
      policy: "from_grant",
    });
    expect(response).toEqual({ operationId: OPERATION_ID });
  });

  it("pre-validates spaceId before invoking", async () => {
    await expect(scopedSetHistoryPolicy("short", "all_retained")).rejects.toThrow(
      "spaceId is invalid",
    );
    expect(invoke).not.toHaveBeenCalled();
  });

  it("passes a backend refusal through untouched", async () => {
    vi.mocked(invoke).mockRejectedValue({ code: "scoped_rejected" });
    await expect(scopedSetHistoryPolicy(SPACE_ID, "from_grant")).rejects.toEqual({
      code: "scoped_rejected",
    });
  });

  it("rejects a malformed response", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: "short" });
    await expect(scopedSetHistoryPolicy(SPACE_ID, "all_retained")).rejects.toThrow();
  });
});
