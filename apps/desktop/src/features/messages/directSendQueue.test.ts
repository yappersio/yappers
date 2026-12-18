import { beforeEach, describe, expect, it, vi } from "vitest";

import { uiSound } from "../../app/sounds/uiSounds";
import { sendDirectMessage, type PacketDeliveryResponse } from "../../bridge/backend";
import { attachmentSelectionVideoSource } from "../../bridge/attachmentThumbnailsBridge";
import { dmSendAttachments } from "../../bridge/dmAttachmentsBridge";
import { drawSenderPosterFromSource } from "../../shared/ui/viewer/videoPoster";
import { createSendQueue } from "../../state/sendQueue";

import type { DmSendFiles } from "./dmAttachmentModel";
import { directSendDependencies, directSendKey, pendingDirectMessage, sendDirect } from "./directSendQueue";
import { dmTray, dmTrayKey } from "./dmTrayStore";

vi.mock("../../app/sounds/uiSounds", () => ({ uiSound: vi.fn() }));
vi.mock("../../bridge/backend", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../bridge/backend")>()),
  sendDirectMessage: vi.fn(),
}));
vi.mock("../../bridge/dmAttachmentsBridge", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../bridge/dmAttachmentsBridge")>()),
  dmSendAttachments: vi.fn(),
}));
vi.mock("../../bridge/attachmentThumbnailsBridge", () => ({
  attachmentSelectionVideoSource: vi.fn(),
}));
vi.mock("../../shared/ui/viewer/videoPoster", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../shared/ui/viewer/videoPoster")>()),
  drawSenderPosterFromSource: vi.fn(),
}));
vi.mock("./ConversationQueryAdapter", () => ({
  conversationQueryAdapter: { refreshNewest: vi.fn() },
}));

const ACCOUNT = "a".repeat(64);
const PEER = "b".repeat(64);
const KEY = directSendKey(ACCOUNT, PEER);
const TARGET = { accountId: ACCOUNT, peerAccountId: PEER };

const FILES: DmSendFiles = {
  selection: { selectionToken: "token", generation: 2 },
  files: [
    { fileName: "report.pdf", sizeBytes: 2_000 },
    { fileName: "photo.png", sizeBytes: 40_000 },
  ],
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

/** A queue of its own, wired to the real send. */
function freshQueue() {
  const queue = createSendQueue(directSendDependencies(sendDirect, vi.fn()));
  return {
    queue,
    rows: () => queue.store.getState().rows[KEY] ?? [],
    status: (localId: string) => queue.store.getState().status[localId],
  };
}

beforeEach(() => {
  vi.mocked(sendDirectMessage).mockReset();
  vi.mocked(dmSendAttachments).mockReset();
  vi.mocked(attachmentSelectionVideoSource).mockReset();
  vi.mocked(drawSenderPosterFromSource).mockReset();
  dmTray.store.setState({ trays: {} });
});

describe("a DM with files in the send queue (test round 1, T29h)", () => {
  it("goes out through dm_send_attachments with its caption and the picked files' reference", async () => {
    vi.mocked(dmSendAttachments).mockResolvedValue(delivered("d1"));
    const { queue } = freshQueue();
    queue.enqueue({ ...TARGET, files: FILES }, "the report and a photo");
    await settle();
    expect(dmSendAttachments).toHaveBeenCalledWith(PEER, "the report and a photo", FILES.selection, null, false, []);
    expect(sendDirectMessage).not.toHaveBeenCalled();
  });

  it("sends files without a caption as none, a blank one too", async () => {
    vi.mocked(dmSendAttachments).mockResolvedValue(delivered("d2"));
    const { queue } = freshQueue();
    queue.enqueue({ ...TARGET, files: FILES }, "");
    await settle();
    queue.enqueue({ ...TARGET, files: FILES }, "  \n ");
    await settle();
    expect(vi.mocked(dmSendAttachments).mock.calls.map((call) => call[1])).toEqual([null, null]);
  });

  it("sends a plain text message as it always did", async () => {
    vi.mocked(sendDirectMessage).mockResolvedValue(delivered("d0"));
    const { queue } = freshQueue();
    queue.enqueue(TARGET, "hello");
    await settle();
    expect(sendDirectMessage).toHaveBeenCalledTimes(1);
    expect(dmSendAttachments).not.toHaveBeenCalled();
  });

  it("waits in its place among the text messages: one at a time, in the order written", async () => {
    const order: string[] = [];
    let releaseFiles: () => void = () => undefined;
    vi.mocked(dmSendAttachments).mockImplementation(
      () =>
        new Promise<PacketDeliveryResponse>((resolve) => {
          order.push("files started");
          releaseFiles = () => {
            order.push("files done");
            resolve(delivered("d3"));
          };
        }),
    );
    vi.mocked(sendDirectMessage).mockImplementation(async () => {
      order.push("text sent");
      return delivered("d4");
    });
    const { queue } = freshQueue();
    queue.enqueue({ ...TARGET, files: FILES }, "files first");
    queue.enqueue(TARGET, "then text");
    await settle();
    // The text message does not overtake the files that are still being staged.
    expect(order).toEqual(["files started"]);
    releaseFiles();
    await settle();
    expect(order).toEqual(["files started", "files done", "text sent"]);
  });

  it("keeps a failed send with its reason, blocks what follows, and a retry sends the same files again", async () => {
    vi.mocked(dmSendAttachments)
      .mockRejectedValueOnce({ code: "dm_attachment_storage_unavailable" })
      .mockResolvedValueOnce(delivered("d5"));
    vi.mocked(sendDirectMessage).mockResolvedValue(delivered("d6"));
    const { queue, status } = freshQueue();
    const filesLocalId = queue.enqueue({ ...TARGET, files: FILES }, "caption");
    queue.enqueue(TARGET, "behind it");
    await settle();
    expect(status(filesLocalId)).toMatchObject({ state: "failed", errorCode: "dm_attachment_storage_unavailable" });
    expect(sendDirectMessage).not.toHaveBeenCalled();

    queue.retry(filesLocalId);
    await settle();
    expect(dmSendAttachments).toHaveBeenCalledTimes(2);
    expect(vi.mocked(dmSendAttachments).mock.calls[1]?.[2]).toEqual(FILES.selection);
    expect(sendDirectMessage).toHaveBeenCalledTimes(1);
  });

  it("lets a discarded failed send go without touching what waits behind it", async () => {
    vi.mocked(dmSendAttachments).mockRejectedValue({ code: "space_attachment_selection_expired" });
    vi.mocked(sendDirectMessage).mockResolvedValue(delivered("d7"));
    const { queue, status } = freshQueue();
    const filesLocalId = queue.enqueue({ ...TARGET, files: FILES }, "caption");
    queue.enqueue(TARGET, "behind it");
    await settle();
    expect(status(filesLocalId)?.errorCode).toBe("space_attachment_selection_expired");
    queue.discard(filesLocalId);
    await settle();
    expect(sendDirectMessage).toHaveBeenCalledTimes(1);
  });

  it("sends the posters only while the conversation's tray still holds a live selection", async () => {
    vi.mocked(dmSendAttachments).mockResolvedValue(delivered("d8"));
    vi.mocked(attachmentSelectionVideoSource).mockResolvedValue(new ArrayBuffer(8));
    vi.mocked(drawSenderPosterFromSource).mockImplementation(async (read, _fileName, _mediaType, live = () => true) => {
      const bytes = await read();
      return live() && bytes.byteLength > 0 ? new Uint8Array([1]) : null;
    });
    const selection = {
      selectionToken: "live-token",
      generation: 3,
      expiresAtMs: String(Date.now() + 60_000),
      files: [{ fileName: "clip.mp4", sizeBytes: "2000" }],
    };
    dmTray.store.setState({
      trays: { [dmTrayKey(TARGET)]: { selection, work: null, errorCode: null } },
    });
    const files: DmSendFiles = {
      selection: { selectionToken: selection.selectionToken, generation: selection.generation },
      files: [{ fileName: "clip.mp4", sizeBytes: 2_000 }],
    };
    await sendDirect({ ...TARGET, files }, "look");
    expect(attachmentSelectionVideoSource).toHaveBeenCalledWith(
      { kind: "directMessage", peerAccountId: PEER }, files.selection, 0,
    );
    expect(drawSenderPosterFromSource).toHaveBeenCalledTimes(1);
    expect(dmSendAttachments).toHaveBeenLastCalledWith(
      PEER, "look", files.selection, null, false, [{ fileIndex: 0, jpeg: "AQ==" }],
    );

    dmTray.store.setState({ trays: {} });
    await sendDirect({ ...TARGET, files }, "");
    expect(attachmentSelectionVideoSource).toHaveBeenCalledTimes(1);
    expect(drawSenderPosterFromSource).toHaveBeenCalledTimes(1);
    expect(dmSendAttachments).toHaveBeenLastCalledWith(PEER, null, files.selection, null, false, []);
  });

  it("queues a send while the network is down like a text: it fails with its code and waits for a retry", async () => {
    vi.mocked(dmSendAttachments).mockRejectedValue({ code: "packet_network_unavailable" });
    const { queue, status } = freshQueue();
    const localId = queue.enqueue({ ...TARGET, files: FILES }, "");
    await settle();
    expect(status(localId)).toMatchObject({ state: "failed", errorCode: "packet_network_unavailable" });
    expect(queue.store.getState().rows[KEY]).toHaveLength(1);
  });
});

describe("pendingDirectMessage", () => {
  it("lists a pending send's files, and a text message none", () => {
    const { queue, rows } = freshQueue();
    vi.mocked(dmSendAttachments).mockReturnValue(new Promise(() => undefined));
    vi.mocked(sendDirectMessage).mockReturnValue(new Promise(() => undefined));
    queue.enqueue({ ...TARGET, files: FILES }, "caption");
    queue.enqueue(TARGET, "plain");
    const [withFiles, plain] = rows().map(pendingDirectMessage);
    expect(withFiles?.text).toBe("caption");
    expect(withFiles?.attachments.map((file) => [file.fileName, file.plaintextBytes])).toEqual([
      ["report.pdf", 2_000],
      ["photo.png", 40_000],
    ]);
    expect(plain?.attachments).toEqual([]);
  });
});

describe("the interface sound of a DM with files (test round 1, T47)", () => {
  beforeEach(() => {
    vi.mocked(uiSound).mockClear();
  });

  it("is heard once the message with its files has been sent, and a text message stays silent", async () => {
    vi.mocked(dmSendAttachments).mockResolvedValue(delivered("d1"));
    vi.mocked(sendDirectMessage).mockResolvedValue(delivered("d2"));
    const { queue } = freshQueue();
    queue.enqueue({ ...TARGET, files: FILES }, "the report");
    await settle();
    expect(vi.mocked(uiSound).mock.calls).toEqual([["transferDone"]]);

    queue.enqueue(TARGET, "hello");
    await settle();
    expect(vi.mocked(uiSound).mock.calls).toEqual([["transferDone"]]);
  });

  it("is silent while the files are still going out, and for a send that failed", async () => {
    vi.mocked(dmSendAttachments).mockRejectedValue({ code: "dm_attachment_send_failed" });
    const { queue } = freshQueue();
    queue.enqueue({ ...TARGET, files: FILES }, "the report");
    await settle();
    expect(uiSound).not.toHaveBeenCalled();
  });
});
