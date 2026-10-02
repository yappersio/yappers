import { invoke } from "@tauri-apps/api/core";
import { describe, expect, it, vi } from "vitest";
import { buildPreviewWorld, createScopedBackend, previewIds } from "../../e2e/preview/index.mjs";
import { scopedModerationLog } from "../bridge/scopedModerationLogBridge";
import { scopedListSpaces } from "../bridge/scopedSpacesBridge";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
describe("labelled moderation log preview contract", () => {
  it("uses the strict reader binding and returns no invented signed history", async () => {
    const world = buildPreviewWorld("default");
    const backend = createScopedBackend(world, { emit: () => {}, revision: () => 1,
      accountId: () => previewIds.localAccountId, deviceId: () => previewIds.localDeviceId });
    vi.mocked(invoke).mockImplementation((command, args) => backend.invoke(command, args));
    const list = await scopedListSpaces();
    const space = list.spaces.find((item) => item.permissions.includes("moderate_messages"))!;
    if (world.snapshot.account.state !== "ready") throw new Error("fixture");
    const result = await scopedModerationLog({ accountId: previewIds.localAccountId, localDeviceId: previewIds.localDeviceId,
      localDeviceGeneration: world.snapshot.account.deviceGeneration, spaceId: space.spaceId });
    expect(result.rows).toEqual([]); expect(result.nextCursor).toBeNull();
  });
});
