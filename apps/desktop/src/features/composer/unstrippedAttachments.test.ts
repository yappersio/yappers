import { describe, expect, it, vi } from "vitest";

vi.mock("../../bridge/attachmentImagePreviewsBridge", () => ({
  attachmentSelectionUnstrippable: vi.fn(),
}));

import { attachmentSelectionUnstrippable } from "../../bridge/attachmentImagePreviewsBridge";
import { askAboutUnstrippedAttachments, type UnstrippedAttachmentsCopy } from "./unstrippedAttachments";

const copy: UnstrippedAttachmentsCopy = {
  title: "This file's details can't be removed. Send it as it is?",
  description: (names) => `${names} may still show who made it, where it came from and when.`,
  confirmLabel: "Send as it is",
};

const selection = {
  selectionToken: "token",
  generation: 1,
  files: [{ fileName: "report.pdf" }, { fileName: "notes.txt" }],
};

describe("a document whose metadata cannot be removed", () => {
  it("asks about the PDF by name and sends it only when the sender agrees", async () => {
    vi.mocked(attachmentSelectionUnstrippable).mockResolvedValue([0]);
    const confirm = vi.fn().mockResolvedValue({ status: "confirmed" });
    await expect(
      askAboutUnstrippedAttachments(confirm, copy, { kind: "spaceChannel", spaceId: "s", channelId: "c" }, selection),
    ).resolves.toBe("sendAnyway");
    expect(confirm).toHaveBeenCalledWith(
      expect.objectContaining({
        title: copy.title,
        description: "report.pdf may still show who made it, where it came from and when.",
        confirmLabel: "Send as it is",
        tone: "danger",
        initialFocus: "cancel",
      }),
    );
  });

  it("cancels when the sender declines and stays quiet when nothing needs asking", async () => {
    vi.mocked(attachmentSelectionUnstrippable).mockResolvedValue([0]);
    const declined = vi.fn().mockResolvedValue({ status: "cancelled" });
    await expect(
      askAboutUnstrippedAttachments(declined, copy, { kind: "directMessage", peerAccountId: "peer" }, selection),
    ).resolves.toBe("cancel");

    vi.mocked(attachmentSelectionUnstrippable).mockResolvedValue([]);
    const quiet = vi.fn();
    await expect(
      askAboutUnstrippedAttachments(quiet, copy, { kind: "directMessage", peerAccountId: "peer" }, selection),
    ).resolves.toBe("send");
    expect(quiet).not.toHaveBeenCalled();
  });

  it("lets native refuse when the check itself fails", async () => {
    vi.mocked(attachmentSelectionUnstrippable).mockRejectedValue(new Error("no"));
    const confirm = vi.fn();
    await expect(
      askAboutUnstrippedAttachments(confirm, copy, { kind: "directMessage", peerAccountId: "peer" }, selection),
    ).resolves.toBe("send");
    expect(confirm).not.toHaveBeenCalled();
  });
});
