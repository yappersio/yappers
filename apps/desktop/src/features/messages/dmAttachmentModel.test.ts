import { describe, expect, it } from "vitest";

import {
  dmAttachmentCardState,
  dmFetchRetryable,
  dmSendRetryable,
  pendingDmAttachments,
} from "./dmAttachmentModel";

describe("dmAttachmentCardState", () => {
  it("maps the wire states onto the card's, a failed download back to downloadable while a try can help", () => {
    expect(dmAttachmentCardState("available", true)).toBe("available");
    expect(dmAttachmentCardState("not_downloaded", true)).toBe("downloadable");
    expect(dmAttachmentCardState("downloading", true)).toBe("transferring");
    expect(dmAttachmentCardState("failed", true)).toBe("downloadable");
  });

  it("marks a failed download that no try can clear unavailable", () => {
    expect(dmAttachmentCardState("failed", false)).toBe("unavailable");
  });
});

describe("dmFetchRetryable", () => {
  it("offers another try for a sender that is offline, an interrupted transfer, the network and the disk", () => {
    for (const code of [
      "dm_attachment_sender_unreachable",
      "dm_attachment_transfer_failed",
      "dm_attachment_network_unavailable",
      "dm_attachment_storage_unavailable",
      "dm_attachment_internal",
      "backend_unavailable",
    ]) {
      expect(dmFetchRetryable(code), code).toBe(true);
    }
  });

  it("offers none once the DM's own state ended it: a block, a cleared conversation, a gone device, a corrupt file", () => {
    for (const code of [
      "dm_attachment_contact_unavailable",
      "dm_attachment_not_found",
      "dm_attachment_sender_device_gone",
      "dm_attachment_corrupt",
      "dm_attachment_invalid_input",
    ]) {
      expect(dmFetchRetryable(code), code).toBe(false);
    }
  });
});

describe("dmSendRetryable", () => {
  it("retries a send the network, the disk or the mailbox failed", () => {
    for (const code of [
      null,
      "packet_network_unavailable",
      "packet_delivery_failed",
      "dm_attachment_storage_unavailable",
      "dm_attachment_internal",
    ]) {
      expect(dmSendRetryable(code), String(code)).toBe(true);
    }
  });

  it("does not retry files the backend let go of, a blocked friend or a caption over its limit", () => {
    for (const code of [
      "space_attachment_selection_expired",
      "space_attachment_selection_invalid",
      "dm_attachment_contact_unavailable",
      "dm_attachment_text_too_long",
      "dm_attachment_invalid_input",
    ]) {
      expect(dmSendRetryable(code), code).toBe(false);
    }
  });
});

describe("pendingDmAttachments", () => {
  it("lists a pending send's files under its local id, in the order picked", () => {
    const files = pendingDmAttachments("local-1", [
      { fileName: "a.pdf", sizeBytes: 10 },
      { fileName: "b.png", sizeBytes: 20 },
    ]);
    expect(files.map((file) => [file.contentId, file.fileName, file.plaintextBytes])).toEqual([
      ["local-1:0", "a.pdf", 10],
      ["local-1:1", "b.png", 20],
    ]);
    expect(files.every((file) => file.state === "available" && file.failure === null)).toBe(true);
  });

  it("lists nothing for a text message", () => {
    expect(pendingDmAttachments("local-2", [])).toEqual([]);
  });
});
