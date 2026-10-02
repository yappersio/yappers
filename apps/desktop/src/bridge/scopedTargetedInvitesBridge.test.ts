import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  parseTargetedInvitesPage,
  scopedTargetedInvites,
  TARGETED_INVITE_LIFECYCLES,
  type TargetedInviteRow,
  type TargetedInvitesPage,
} from "./scopedTargetedInvitesBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const binding = {
  accountId: "a".repeat(64),
  localDeviceId: "b".repeat(64),
  localDeviceGeneration: 1,
  spaceId: "c".repeat(64),
};
const row: TargetedInviteRow = {
  inviteOperationId: "d".repeat(64),
  targetAccountId: "e".repeat(64),
  issuedAtMs: 1_000,
  expiresAtMs: 2_000,
  lifecycle: "available",
  acceptedOperationId: null,
};
const page = (): TargetedInvitesPage => ({
  ...binding,
  capturedAtMs: 1_500,
  rows: [{ ...row }],
  partial: true,
  nextCursor: '{"after":"opaque"}',
});

beforeEach(() => vi.mocked(invoke).mockReset());

describe("targeted invites bridge", () => {
  it("passes the opaque native cursor unchanged and checks the reader echo", async () => {
    vi.mocked(invoke).mockResolvedValue(page());
    expect(await scopedTargetedInvites(binding, '{"native":"cursor"}')).toEqual(page());
    expect(invoke).toHaveBeenCalledExactlyOnceWith("scoped_targeted_invites", {
      spaceId: binding.spaceId,
      cursor: '{"native":"cursor"}',
    });
  });

  it.each(TARGETED_INVITE_LIFECYCLES)("accepts the native %s lifecycle", (lifecycle) => {
    const acceptedOperationId = lifecycle === "used" ? "f".repeat(64) : null;
    const parsed = parseTargetedInvitesPage(
      { ...page(), rows: [{ ...row, lifecycle, acceptedOperationId }] },
      binding,
    );
    expect(parsed.rows[0]?.lifecycle).toBe(lifecycle);
  });

  it.each(["accountId", "localDeviceId", "localDeviceGeneration", "spaceId"] as const)(
    "rejects an answer for another reader (%s)",
    (field) => {
      const changed = { ...page(), [field]: field === "localDeviceGeneration" ? 2 : "9".repeat(64) };
      expect(() => parseTargetedInvitesPage(changed, binding)).toThrow();
    },
  );

  it.each([
    { lifecycle: "pending" },
    { lifecycle: "delivered" },
    { lifecycle: "used" },
    { acceptedOperationId: "f".repeat(64) },
    { targetAccountId: "unknown" },
    { issuedAtMs: -1 },
    { expiresAtMs: 1.5 },
    { issuerAccountId: "a".repeat(64) },
    { deliveryId: "delivery" },
  ])("rejects an invalid or extra row field: %j", (change) => {
    expect(() => parseTargetedInvitesPage({ ...page(), rows: [{ ...row, ...change }] }, binding)).toThrow();
  });

  it("rejects excess rows, duplicates, invented totals and malformed cursors", () => {
    for (const change of [
      {
        rows: Array.from({ length: 101 }, (_, index) => ({
          ...row,
          inviteOperationId: index.toString(16).padStart(64, "0"),
        })),
      },
      { rows: [row, row] },
      { nextCursor: "" },
      { nextCursor: "x".repeat(1025) },
      { nextCursor: "more", partial: false },
      { total: 50 },
      { capturedAtMs: Infinity },
    ]) {
      expect(() => parseTargetedInvitesPage({ ...page(), ...change }, binding)).toThrow();
    }
  });

  it("keeps an empty page with a cursor as more to read, not as an empty history", () => {
    const empty = parseTargetedInvitesPage({ ...page(), rows: [] }, binding);
    expect(empty).toMatchObject({ rows: [], partial: true, nextCursor: '{"after":"opaque"}' });
  });

  it("refuses an invalid binding or cursor before any IPC", async () => {
    await expect(scopedTargetedInvites({ ...binding, localDeviceGeneration: 0 })).rejects.toThrow();
    await expect(scopedTargetedInvites(binding, "x".repeat(1025))).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });
});
