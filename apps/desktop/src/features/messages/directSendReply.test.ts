import { beforeEach, describe, expect, it, vi } from "vitest";

import { sendDirectMessage, type PacketDeliveryResponse } from "../../bridge/backend";
import { dmSendAttachments } from "../../bridge/dmAttachmentsBridge";
import { createSendQueue } from "../../state/sendQueue";
import type { ComposerReply } from "../composer/replyModel";

import type { DmSendFiles } from "./dmAttachmentModel";
import {
  directSendDependencies,
  directSendKey,
  pendingDirectMessage,
  sendDirect,
  type DirectSendTarget,
} from "./directSendQueue";

vi.mock("../../app/sounds/uiSounds", () => ({ uiSound: vi.fn() }));
vi.mock("../../bridge/backend", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../bridge/backend")>()),
  sendDirectMessage: vi.fn(),
}));
vi.mock("../../bridge/dmAttachmentsBridge", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../bridge/dmAttachmentsBridge")>()),
  dmSendAttachments: vi.fn(),
}));
vi.mock("./ConversationQueryAdapter", () => ({
  conversationQueryAdapter: { refreshNewest: vi.fn() },
}));

const ACCOUNT = "a".repeat(64);
const PEER = "b".repeat(64);
const TARGET: DirectSendTarget = { accountId: ACCOUNT, peerAccountId: PEER };
const REPLY: ComposerReply = {
  targetId: "e".repeat(32),
  authorAccountId: PEER,
  authorName: "Aiko",
  own: false,
  excerpt: "Did you see it?",
  hasAttachments: false,
};
const FILES: DmSendFiles = {
  selection: { selectionToken: "token", generation: 1 },
  files: [{ fileName: "photo.png", sizeBytes: 40_000 }],
};

function delivered(deliveryId: string): PacketDeliveryResponse {
  return {
    revision: 1,
    snapshot: null,
    accountId: ACCOUNT,
    peerAccountId: PEER,
    deliveryId,
    packetId: `packet-${deliveryId}`,
    deliveryPath: "direct_receipt",
    receiptVerified: false,
    outboxPending: false,
    deliveryStateDegraded: false,
    snapshotRefreshFailed: false,
  };
}

/** Lets the queue's loop run past its awaits. */
async function settle() {
  for (let round = 0; round < 8; round += 1) await Promise.resolve();
}

beforeEach(() => {
  vi.mocked(sendDirectMessage).mockReset();
  vi.mocked(dmSendAttachments).mockReset();
});

describe("a direct message that answers another (test round 1, T20)", () => {
  it("goes out as a reply with the delivery id of the DM it answers", async () => {
    vi.mocked(sendDirectMessage).mockResolvedValue(delivered("d1"));
    await sendDirect({ ...TARGET, replyTo: REPLY }, "yes, I did");
    expect(sendDirectMessage).toHaveBeenCalledWith(PEER, "yes, I did", REPLY.targetId, null);
  });

  it("goes out through sendDirectMessage without one, as a text DM now does", async () => {
    vi.mocked(sendDirectMessage).mockResolvedValue(delivered("d2"));
    await sendDirect(TARGET, "hello");
    expect(sendDirectMessage).toHaveBeenCalledWith(PEER, "hello", null, null);
  });

  it("refuses a draft that does not encode, an answer too, before anything is sent", async () => {
    await expect(sendDirect({ ...TARGET, replyTo: REPLY }, "")).rejects.toEqual({ code: "message_empty" });
    await expect(sendDirect({ ...TARGET, replyTo: REPLY }, "x".repeat(20_000))).rejects.toEqual({
      code: "message_too_large",
    });
    expect(sendDirectMessage).not.toHaveBeenCalled();
  });

  it("passes the delivery id along with the files it carries", async () => {
    vi.mocked(dmSendAttachments).mockResolvedValue(delivered("d3"));
    await sendDirect({ ...TARGET, files: FILES, replyTo: REPLY }, "the photo");
    expect(dmSendAttachments).toHaveBeenCalledWith(PEER, "the photo", FILES.selection, REPLY.targetId, false, []);
    await sendDirect({ ...TARGET, files: FILES }, "");
    expect(vi.mocked(dmSendAttachments).mock.calls[1]).toEqual([PEER, null, FILES.selection, null, false, []]);
  });

  it("keeps its answer through the queue and through a retry", async () => {
    vi.mocked(sendDirectMessage)
      .mockRejectedValueOnce({ code: "packet_send_failed" })
      .mockResolvedValue(delivered("d4"));
    const queue = createSendQueue(directSendDependencies(sendDirect, vi.fn()));
    const localId = queue.enqueue({ ...TARGET, replyTo: REPLY }, "yes, I did");
    await settle();
    expect(queue.store.getState().status[localId]?.state).toBe("failed");
    queue.retry(localId);
    await settle();
    expect(vi.mocked(sendDirectMessage).mock.calls.map((call) => call[2])).toEqual([REPLY.targetId, REPLY.targetId]);
  });

  it("shows the pending row quoting the DM it answers, as the confirmed one will", () => {
    const row = {
      localId: "local-1",
      requestId: null,
      key: directSendKey(ACCOUNT, PEER),
      target: { ...TARGET, replyTo: REPLY },
      text: "yes, I did",
      createdAtMs: 9,
    };
    expect(pendingDirectMessage(row).replyTo).toEqual({
      deliveryId: REPLY.targetId,
      state: "available",
      authorAccountId: PEER,
      excerpt: "Did you see it?",
      mentionsReader: false,
    });
    expect(pendingDirectMessage({ ...row, target: TARGET }).replyTo).toBeNull();
  });
});
