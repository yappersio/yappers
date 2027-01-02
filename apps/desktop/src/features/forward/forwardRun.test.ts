import { beforeEach, describe, expect, it, vi } from "vitest";

import { directStickerBytes, sendDirectMessage, sendDirectSticker } from "../../bridge/backend";
import { stageForwardedAttachment } from "../../bridge/composerAttachmentsBridge";
import { discardDmAttachmentSelection, dmSendAttachments } from "../../bridge/dmAttachmentsBridge";
import { scopedSendAttachments } from "../../bridge/scopedAttachmentsBridge";
import { expressionsDelete, expressionsStoreSticker } from "../../bridge/scopedExpressionsBridge";

import { outgoingVideoPosters } from "../attachments/outgoingVideoPosters";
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

vi.mock("../../bridge/composerAttachmentsBridge", () => ({ stageForwardedAttachment: vi.fn() }));
vi.mock("../../bridge/dmAttachmentsBridge", async (original) => ({
  ...(await original<typeof import("../../bridge/dmAttachmentsBridge")>()),
  discardDmAttachmentSelection: vi.fn(async () => undefined), dmSendAttachments: vi.fn(async () => undefined),
}));
vi.mock("../../bridge/scopedAttachmentsBridge", async (original) => ({
  ...(await original<typeof import("../../bridge/scopedAttachmentsBridge")>()), scopedSendAttachments: vi.fn(async () => undefined),
}));
vi.mock("../attachments/outgoingVideoPosters", () => ({ outgoingVideoPosters: vi.fn(async () => []) }));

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

describe("a forward that ends while it runs", () => {
  const text: ForwardPayload = { text: "MARKER", files: [], sticker: null };
  const chats: ForwardTarget[] = ["1", "2", "3"].map((id) => ({ kind: "dm", peerAccountId: id.repeat(64), name: id }));
  const locked = (chat: ForwardTarget) => ({ target: chat, ok: false, errorCode: "chat_locked" });
  beforeEach(() => vi.mocked(sendDirectMessage).mockReset().mockResolvedValue(undefined as never));

  it("sends to no further chat", async () => {
    let going = true;
    vi.mocked(sendDirectMessage).mockImplementation(async () => { going = false; return undefined as never; });
    await expect(runForward(text, chats, () => going)).resolves.toEqual([{ target: chats[0], ok: true }, locked(chats[1]!), locked(chats[2]!)]);
    expect(sendDirectMessage).toHaveBeenCalledTimes(1);
  });

  it("does not send files it had begun to prepare, and lets them go", async () => {
    let going = true;
    vi.mocked(dmSendAttachments).mockClear();
    vi.mocked(stageForwardedAttachment).mockImplementation(async () => {
      going = false;
      return { selectionToken: "t", generation: 0, expiresAtMs: "1", files: [] };
    });
    const files = [{ kind: "dm", peerAccountId: PEER, deliveryId: "d", contentId: "c", fileName: "a.pdf", mediaType: "application/pdf", plaintextBytes: 1, available: true }] as const;
    await expect(runForward({ ...text, files }, [chats[0]!], () => going)).resolves.toEqual([locked(chats[0]!)]);
    expect(dmSendAttachments).not.toHaveBeenCalled();
    expect(discardDmAttachmentSelection).toHaveBeenCalledWith("1".repeat(64), "t");
  });
});

describe("forwarding a video", () => {
  it("draws its poster again for a direct chat, and sends the video alone to a Space", async () => {
    const selection = { selectionToken: "t", generation: 2, expiresAtMs: "1", files: [{ fileName: "clip.mp4", sizeBytes: "5" }] };
    const poster = { fileIndex: 0, jpeg: "AA==" };
    vi.mocked(stageForwardedAttachment).mockReset().mockResolvedValue(selection);
    vi.mocked(dmSendAttachments).mockClear();
    vi.mocked(outgoingVideoPosters).mockClear().mockResolvedValue([poster]);
    const files = [{ kind: "dm", peerAccountId: PEER, deliveryId: "d", contentId: "c", fileName: "clip.mp4", mediaType: "video/mp4", plaintextBytes: 5, available: true }] as const;
    const space: ForwardTarget = { kind: "channel", spaceId: "5".repeat(64), channelId: "6".repeat(64), name: "general", spaceName: "Makers", group: false };
    await runForward({ text: "", files, sticker: null }, [target, space]);
    const ref = { selectionToken: "t", generation: 2 };
    expect(dmSendAttachments).toHaveBeenCalledExactlyOnceWith("d".repeat(64), null, ref, null, true, [poster]);
    expect(scopedSendAttachments).toHaveBeenCalledExactlyOnceWith(space.spaceId, space.channelId, null, ref, null, [], [], null, true);
  });
});
