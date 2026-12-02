import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { MODERATION_LOG_ACTIONS, parseModerationLogPage, scopedModerationLog,
  type ModerationLogPage, type ModerationLogRow } from "./scopedModerationLogBridge";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const binding = { accountId: "a".repeat(64), localDeviceId: "b".repeat(64), localDeviceGeneration: 1, spaceId: "c".repeat(64) };
const row: ModerationLogRow = { operationId: "d".repeat(64), actorAccountId: "e".repeat(64), actorDisplayName: "Ada",
  createdAtMs: 1234, action: "message_deleted", status: "effective", reason: null, targetAccountId: null,
  channelId: "f".repeat(64), targetOperationId: "1".repeat(64), roleId: null, untilMs: null, joinMax: null, joinPerMinutes: null, voidable: false, arrivedAfterRemoval: false };
const page = (): ModerationLogPage => ({ ...binding, capturedAtMs: 1235, rows: [{ ...row }], partial: true, nextCursor: '{"scope":"opaque"}' });
beforeEach(() => vi.mocked(invoke).mockReset());
describe("moderation log bridge", () => {
  it("reads a timeout's end and a join guard's rate, and rejects one that is not a count", () => {
    const timed = { ...row, action: "member_timed_out" as const, untilMs: 5_000 };
    expect(parseModerationLogPage({ ...page(), rows: [timed] }, binding).rows[0]!.untilMs).toBe(5_000);
    const guard = { ...row, action: "join_guard_set" as const, joinMax: 20, joinPerMinutes: 10 };
    const parsed = parseModerationLogPage({ ...page(), rows: [guard] }, binding).rows[0]!;
    expect([parsed.joinMax, parsed.joinPerMinutes]).toEqual([20, 10]);
    expect(() => parseModerationLogPage({ ...page(), rows: [{ ...row, untilMs: -1 }] }, binding)).toThrow();
    expect(() => parseModerationLogPage({ ...page(), rows: [{ ...row, joinMax: "many" }] }, binding)).toThrow();
  });
  it("reads the ownership actions, and a newer build's action as a generic change", () => {
    for (const action of ["ownership_offered", "ownership_accepted", "ownership_offer_closed"]) {
      expect(MODERATION_LOG_ACTIONS).toContain(action);
      expect(parseModerationLogPage({ ...page(), rows: [{ ...row, action }] }, binding).rows[0]!.action).toBe(action);
    }
    expect(MODERATION_LOG_ACTIONS).not.toContain("ownership_transferred");
    const unknown = parseModerationLogPage({ ...page(), rows: [{ ...row, action: "from_a_newer_build" }] }, binding);
    expect(unknown.rows[0]!.action).toBe("unknown");
    expect(() => parseModerationLogPage({ ...page(), rows: [{ ...row, action: "" }] }, binding)).toThrow();
    expect(() => parseModerationLogPage({ ...page(), rows: [{ ...row, action: 7 }] }, binding)).toThrow();
  });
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
    { action: 7 }, { status: "rejected" }, { reason: "invented" }, { actorAccountId: "unknown" },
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
