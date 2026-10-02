import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { buildPreviewWorld, createScopedBackend, previewIds } from "../../e2e/preview/index.mjs";
import { scopedCancelInvite, scopedCreateInviteLink } from "../bridge/scopedInvitesBridge";
import { scopedTargetedInvites } from "../bridge/scopedTargetedInvitesBridge";
import { createSpaceShortCode } from "../bridge/shortCodesBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

// The labelled preview of "Invites you sent" (e2e/preview/scoped-spaces.mjs): the invites this
// preview made, through the strict bridge parser, with no signed history invented.

const HUB_DEV = previewIds.space("hub-dev");
const AIKO = previewIds.account("aiko");
const MERT = previewIds.account("mert");

function install() {
  const world = buildPreviewWorld("default");
  const backend = createScopedBackend(world, {
    emit: () => undefined,
    revision: () => 1,
    accountId: () => previewIds.localAccountId,
    deviceId: () => previewIds.localDeviceId,
  });
  vi.mocked(invoke).mockImplementation((command, args) => backend.invoke(command, args));
  if (world.snapshot.account.state !== "ready") throw new Error("fixture");
  return {
    accountId: previewIds.localAccountId,
    localDeviceId: previewIds.localDeviceId,
    localDeviceGeneration: world.snapshot.account.deviceGeneration,
    spaceId: HUB_DEV,
  };
}

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("the preview's sent invites", () => {
  it("lists the invites and the codes for one person it made, and a revoked one as revoked", async () => {
    const binding = install();
    expect((await scopedTargetedInvites(binding)).rows).toEqual([]);
    const link = await scopedCreateInviteLink(HUB_DEV, AIKO);
    const code = await createSpaceShortCode(HUB_DEV, MERT);
    await scopedCancelInvite(HUB_DEV, link.inviteOperationId);
    const page = await scopedTargetedInvites(binding);
    expect(page.rows.map((row) => [row.inviteOperationId, row.targetAccountId, row.lifecycle])).toEqual([
      [link.inviteOperationId, AIKO, "revoked"],
      [code.inviteOperationId, MERT, "available"],
    ]);
    expect(page).toMatchObject({ partial: false, nextCursor: null });
  });

  it("refuses to revoke an invite twice", async () => {
    install();
    const link = await scopedCreateInviteLink(HUB_DEV, AIKO);
    await scopedCancelInvite(HUB_DEV, link.inviteOperationId);
    await expect(scopedCancelInvite(HUB_DEV, link.inviteOperationId)).rejects.toMatchObject({
      code: "scoped_rejected",
    });
  });
});
