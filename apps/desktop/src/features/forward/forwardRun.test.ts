import { beforeEach, describe, expect, it, vi } from "vitest";

import { directStickerBytes, sendDirectSticker } from "../../bridge/backend";
import { expressionsDelete, expressionsStoreSticker } from "../../bridge/scopedExpressionsBridge";

import type { ForwardPayload, ForwardTarget } from "./forwardModel";
import { runForward } from "./forwardRun";

vi.mock("../../bridge/backend", () => ({
  directStickerBytes: vi.fn(),
  discardSpaceAttachmentSelection: vi.fn(),
  sendDirectMessage: vi.fn(),
  sendDirectSticker: vi.fn(),
}));
vi.mock("../../bridge/scopedExpressionsBridge", () => ({
  expressionsDelete: vi.fn(),
  expressionsStoreSticker: vi.fn(),
  scopedSendSticker: vi.fn(),
  scopedStickerBytes: vi.fn(),
}));

const STICKER_ID = "c".repeat(64);
const PEER = "b".repeat(64);
const target: ForwardTarget = { kind: "dm", peerAccountId: "d".repeat(64) } as ForwardTarget;

function payload(): ForwardPayload {
  return {
    text: "",
    files: [],
    sticker: { kind: "dm", peerAccountId: PEER, deliveryId: "e".repeat(64), title: "Wave" },
  } as unknown as ForwardPayload;
}

function stored(created: boolean) {
  return { stickerId: STICKER_ID, title: "", width: 64, height: 64, encodedBytes: 10, created, pending: false };
}

beforeEach(() => {
  vi.mocked(directStickerBytes).mockReset().mockResolvedValue(Uint8Array.of(1, 2, 3));
  vi.mocked(sendDirectSticker).mockReset().mockResolvedValue(undefined as never);
  vi.mocked(expressionsDelete).mockReset().mockResolvedValue(undefined);
  vi.mocked(expressionsStoreSticker).mockReset();
});

describe("runForward with a sticker", () => {
  it("keeps the sticker file a received DM sticker already held", async () => {
    vi.mocked(expressionsStoreSticker).mockResolvedValue(stored(false));
    const outcomes = await runForward(payload(), [target]);
    expect(outcomes).toEqual([{ target, ok: true }]);
    expect(sendDirectSticker).toHaveBeenCalledWith(target.kind === "dm" ? target.peerAccountId : "", STICKER_ID, "Wave", null, null, true);
    expect(expressionsDelete).not.toHaveBeenCalled();
  });

  it("removes the sticker file only this forward wrote", async () => {
    vi.mocked(expressionsStoreSticker).mockResolvedValue(stored(true));
    await runForward(payload(), [target]);
    expect(expressionsDelete).toHaveBeenCalledWith(STICKER_ID);
  });
});
