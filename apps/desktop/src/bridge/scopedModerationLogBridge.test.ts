import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { MODERATION_LOG_ACTIONS, parseModerationLogPage, scopedModerationLog,
  type ModerationLogPage, type ModerationLogRow } from "./scopedModerationLogBridge";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const binding = { accountId: "a".repeat(64), localDeviceId: "b".repeat(64), localDeviceGeneration: 1, spaceId: "c".repeat(64) };
const row: ModerationLogRow = { operationId: "d".repeat(64), actorAccountId: "e".repeat(64), actorDisplayName: "Ada",
  createdAtMs: 1234, action: "message_deleted", status: "effective", reason: null, targetAccountId: null,
  channelId: "f".repeat(64), targetOperationId: "1".repeat(64), roleId: null, voidable: false, arrivedAfterRemoval: false };
const page = (): ModerationLogPage => ({ ...binding, capturedAtMs: 1235, rows: [{ ...row }], partial: true, nextCursor: '{"scope":"opaque"}' });
beforeEach(() => vi.mocked(invoke).mockReset());
describe("moderation log bridge", () => {
  it("passes the opaque native cursor unchanged and checks the reader echo", async () => {
    vi.mocked(invoke).mockResolvedValue(page());
    expect(await scopedModerationLog(binding, '{"native":"cursor"}')).toEqual(page());
    expect(invoke).toHaveBeenCalledExactlyOnceWith("scoped_moderation_log", { spaceId: binding.spaceId, cursor: '{"native":"cursor"}' });
  });
  it.each(MODERATION_LOG_ACTIONS)("accepts the native %s action", (action) => {
    expect(parseModerationLogPage({ ...page(), rows: [{ ...row, action }] }, binding).rows[0]!.action).toBe(action);
  });
  it.each(["accountId", "localDeviceId", "localDeviceGeneration", "spaceId"] as const)("rejects a mismatched %s", (field) => {
    expect(() => parseModerationLogPage({ ...page(), [field]: field === "localDeviceGeneration" ? 2 : "9".repeat(64) }, binding)).toThrow();
  });
  it.each([
    { action: "refused_attempt" }, { status: "rejected" }, { reason: "invented" }, { actorAccountId: "unknown" },
    { createdAtMs: -1 }, { actorDisplayName: "A".repeat(129) }, { targetOperationId: "bad" }, { plaintext: "hidden" },
  ])("rejects invalid or extra row fields: %j", (change) => {
    expect(() => parseModerationLogPage({ ...page(), rows: [{ ...row, ...change }] }, binding)).toThrow();
  });
  it("rejects excess rows, duplicates, unknown page fields and oversized cursors", () => {
    for (const change of [{ rows: Array.from({ length: 101 }, () => row) }, { rows: [row, row] },
      { nextCursor: "" }, { nextCursor: "é".repeat(1025) }, { total: 50 }, { capturedAtMs: Infinity }]) {
      expect(() => parseModerationLogPage({ ...page(), ...change }, binding)).toThrow();
    }
  });
  it("accepts empty partial pages with no continuation without claiming completeness", () => {
    expect(parseModerationLogPage({ ...page(), rows: [], partial: true, nextCursor: null }, binding)).toMatchObject({ partial: true, nextCursor: null });
  });
  it("rejects invalid request bindings and cursors before IPC", async () => {
    await expect(scopedModerationLog({ ...binding, localDeviceGeneration: 0 })).rejects.toThrow();
    await expect(scopedModerationLog(binding, "x".repeat(2049))).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });
});
