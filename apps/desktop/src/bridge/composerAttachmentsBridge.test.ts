import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  addDroppedAttachments,
  bytesToBase64,
  stagePastedAttachment,
  type AttachmentBase,
  type FilesTarget,
} from "./composerAttachmentsBridge";
import { commandErrorCode } from "./scopedValidation";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const SPACE_ID = "4".repeat(64);
const CHANNEL_ID = "5".repeat(64);
const PEER_ID = "1".repeat(64);
/** A canonical, 32-byte, non-all-zero base64url selection token, as `backend.test.ts` uses. */
const SELECTION_TOKEN = `${"B".repeat(42)}A`;

const SPACE: FilesTarget = { kind: "space", spaceId: SPACE_ID, channelId: CHANNEL_ID };
const DM: FilesTarget = { kind: "dm", peerAccountId: PEER_ID };
const BASE: AttachmentBase = { selectionToken: SELECTION_TOKEN, generation: 2 };

const selection = {
  selectionToken: SELECTION_TOKEN,
  files: [
    { fileName: "image.png", sizeBytes: "9" },
    { fileName: "note.txt", sizeBytes: "4" },
  ],
  expiresAtMs: "1800000000000",
  generation: 3,
};

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("bytesToBase64", () => {
  it("is standard base64, whatever the size", () => {
    expect(bytesToBase64(new Uint8Array())).toBe("");
    expect(bytesToBase64(new TextEncoder().encode("png bytes"))).toBe("cG5nIGJ5dGVz");
    // Far past one chunk: the answer still is what the platform encodes.
    const large = Uint8Array.from({ length: 100_003 }, (_, index) => (index * 31) % 256);
    let binary = "";
    for (const byte of large) binary += String.fromCharCode(byte);
    expect(bytesToBase64(large)).toBe(btoa(binary));
    expect(Uint8Array.from(atob(bytesToBase64(large)), (character) => character.charCodeAt(0))).toEqual(large);
  });
});

describe("pasted files", () => {
  it("stages the bytes for a Space channel, starting a selection when the tray is empty", async () => {
    vi.mocked(invoke).mockResolvedValue({ ...selection, generation: 0 });
    const answer = await stagePastedAttachment(SPACE, null, "image.png", new TextEncoder().encode("png bytes"));
    expect(invoke).toHaveBeenCalledWith("stage_pasted_space_attachment", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      base: null,
      fileName: "image.png",
      data: "cG5nIGJ5dGVz",
    });
    expect(answer.generation).toBe(0);
    expect(answer.files.map((file) => file.fileName)).toEqual(["image.png", "note.txt"]);
  });

  it("stages the bytes for a DM, adding to the selection the tray holds", async () => {
    vi.mocked(invoke).mockResolvedValue(selection);
    await stagePastedAttachment(DM, BASE, "message.txt", new TextEncoder().encode("hi"));
    expect(invoke).toHaveBeenCalledWith("stage_pasted_dm_attachment", {
      peerAccountId: PEER_ID,
      base: { selectionToken: SELECTION_TOKEN, generation: 2 },
      fileName: "message.txt",
      data: "aGk=",
    });
  });

  it("sends the base as its token and generation only, whatever else the caller's object holds", async () => {
    vi.mocked(invoke).mockResolvedValue(selection);
    const wide = { ...BASE, files: [], expiresAtMs: "1" } as AttachmentBase;
    await stagePastedAttachment(DM, wide, "a.txt", new Uint8Array([1]));
    const call = vi.mocked(invoke).mock.calls[0];
    expect((call?.[1] as { base: unknown }).base).toEqual({ selectionToken: SELECTION_TOKEN, generation: 2 });
  });

  it("refuses a malformed target or base before anything is sent", async () => {
    const bytes = new Uint8Array([1]);
    await expect(
      stagePastedAttachment({ kind: "space", spaceId: "nope", channelId: CHANNEL_ID }, null, "a.txt", bytes),
    ).rejects.toThrow();
    await expect(stagePastedAttachment({ kind: "dm", peerAccountId: "x" }, null, "a.txt", bytes)).rejects.toThrow();
    await expect(
      stagePastedAttachment(DM, { selectionToken: "short", generation: 0 }, "a.txt", bytes),
    ).rejects.toThrow();
    await expect(
      stagePastedAttachment(DM, { selectionToken: SELECTION_TOKEN, generation: -1 }, "a.txt", bytes),
    ).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("hands the backend's refusal on with its code", async () => {
    vi.mocked(invoke).mockRejectedValue({ code: "space_attachment_paste_too_large" });
    const error = await stagePastedAttachment(DM, null, "a.txt", new Uint8Array([1])).catch(
      (caught: unknown) => caught,
    );
    expect(commandErrorCode(error)).toBe("space_attachment_paste_too_large");
  });

  it("rejects an answer that is no selection", async () => {
    vi.mocked(invoke).mockResolvedValue({ ...selection, extra: true });
    await expect(stagePastedAttachment(DM, null, "a.txt", new Uint8Array([1]))).rejects.toThrow();
  });
});

describe("dropped files", () => {
  it("names the paths for a Space channel and for a DM, with the tray's selection as the base", async () => {
    vi.mocked(invoke).mockResolvedValue(selection);
    await addDroppedAttachments(SPACE, BASE, ["C:\\Users\\Deniz\\report.pdf"]);
    expect(invoke).toHaveBeenLastCalledWith("add_dropped_space_attachments", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      base: BASE,
      paths: ["C:\\Users\\Deniz\\report.pdf"],
    });
    await addDroppedAttachments(DM, null, ["C:\\a.txt", "C:\\b.txt"]);
    expect(invoke).toHaveBeenLastCalledWith("add_dropped_dm_attachments", {
      peerAccountId: PEER_ID,
      base: null,
      paths: ["C:\\a.txt", "C:\\b.txt"],
    });
  });

  it("refuses a malformed target before anything is sent, and hands a refusal on with its code", async () => {
    await expect(addDroppedAttachments({ kind: "dm", peerAccountId: "x" }, null, ["C:\\a.txt"])).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
    vi.mocked(invoke).mockRejectedValue({ code: "space_attachment_source_unavailable" });
    const error = await addDroppedAttachments(SPACE, null, ["C:\\gone.txt"]).catch((caught: unknown) => caught);
    expect(commandErrorCode(error)).toBe("space_attachment_source_unavailable");
  });
});
