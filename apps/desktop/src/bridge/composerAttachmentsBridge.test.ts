import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { ATTACHMENT_MAX_FILE_BYTES } from "../shared/format/attachmentLimits";

import {
  addDroppedAttachments,
  addDroppedAttachmentsByGrant,
  PASTE_MAX_BYTES,
  PASTE_PIECE_BYTES,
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

afterEach(() => {
  vi.unstubAllGlobals();
});

/** A header as the backend decodes it. */
function parseHeader(encoded: string): Record<string, unknown> {
  const binary = atob(encoded);
  return JSON.parse(new TextDecoder().decode(Uint8Array.from(binary, (character) => character.charCodeAt(0))));
}

/** A piece's header, decoded as the backend decodes it. */
function headerOf(call: unknown[] | undefined): Record<string, unknown> {
  const options = call?.[2] as { headers: Record<string, string> };
  return parseHeader(options.headers["x-yappers-paste"]!);
}

/** Standard base64 of some bytes, as the Android request carries them. */
function base64Of(bytes: Uint8Array): string {
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary);
}

const done = (value: unknown) => ({ kind: "done", selection: value });
const UPLOAD = "ab".repeat(16);
const blobOf = (bytes: Uint8Array) => new Blob([bytes as BlobPart]);

describe("pasted files", () => {
  it("sends a small paste as one raw piece naming the Space channel, starting a selection", async () => {
    vi.mocked(invoke).mockResolvedValue(done({ ...selection, generation: 0 }));
    const bytes = new TextEncoder().encode("png bytes");
    const answer = await stagePastedAttachment(SPACE, null, "image.png", blobOf(bytes));
    const call = vi.mocked(invoke).mock.calls[0];
    expect(call?.[0]).toBe("stage_pasted_attachment");
    expect(call?.[1]).toEqual(bytes);
    expect(headerOf(call)).toEqual({
      target: { kind: "space", spaceId: SPACE_ID, channelId: CHANNEL_ID },
      base: null, fileName: "image.png", size: 9, upload: null,
    });
    expect(answer.generation).toBe(0);
    expect(answer.files.map((file) => file.fileName)).toEqual(["image.png", "note.txt"]);
  });

  it("takes the attachment content bound, pinned to the backend's number", () => {
    expect(PASTE_MAX_BYTES).toBe(ATTACHMENT_MAX_FILE_BYTES);
    expect(PASTE_MAX_BYTES).toBe(4_397_979_401_874);
  });

  it("reads a large blob one slice at a time, never the whole file", async () => {
    vi.mocked(invoke)
      .mockResolvedValueOnce({ kind: "partial", upload: UPLOAD })
      .mockResolvedValueOnce(done(selection));
    const slice = vi.fn((start: number, end: number) => ({
      arrayBuffer: async () => new Uint8Array(end - start).buffer,
    }));
    const content = { size: PASTE_PIECE_BYTES + 5, slice } as unknown as Blob;
    await stagePastedAttachment(DM, null, "film.mp4", content);
    expect(slice.mock.calls).toEqual([
      [0, PASTE_PIECE_BYTES],
      [PASTE_PIECE_BYTES, PASTE_PIECE_BYTES + 5],
    ]);
    expect(Object.hasOwn(content, "arrayBuffer")).toBe(false);
  });

  it("cancels after a partial drop and releases exactly the pending token", async () => {
    const cancel = new AbortController();
    vi.mocked(invoke).mockResolvedValueOnce({ kind: "partial", upload: UPLOAD })
      .mockRejectedValueOnce({ code: "space_attachment_paste_invalid" });
    const update = vi.fn(() => cancel.abort());
    const blob = blobOf(new Uint8Array(PASTE_PIECE_BYTES * 2));
    await expect(stagePastedAttachment(DM, BASE, "film.mp4", blob, { signal: cancel.signal, update }))
      .rejects.toMatchObject({ name: "AbortError" });
    expect(update).toHaveBeenCalledWith("film.mp4", 0.5);
    const calls = vi.mocked(invoke).mock.calls;
    expect(calls).toHaveLength(2);
    expect(headerOf(calls[1]).upload).toBe(UPLOAD);
    expect(calls[1]?.[1]).toEqual(new Uint8Array());
  });

  it("sends a piece as one base64 string and its header on Android", async () => {
    vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 (Linux; Android 14)" });
    vi.mocked(invoke).mockResolvedValue(done(selection));
    const bytes = new Uint8Array([0, 1, 2, 128, 255]);
    await stagePastedAttachment(DM, BASE, "image.png", blobOf(bytes));
    const call = vi.mocked(invoke).mock.calls[0];
    expect(call?.[0]).toBe("stage_pasted_attachment");
    expect(call?.length).toBe(2);
    const body = call?.[1] as { header: string; piece: string };
    expect(Object.keys(body).sort()).toEqual(["header", "piece"]);
    expect(body.piece).toBe(base64Of(bytes));
    expect(parseHeader(body.header)).toEqual({
      target: { kind: "dm", peerAccountId: PEER_ID },
      base: { selectionToken: SELECTION_TOKEN, generation: 2 },
      fileName: "image.png",
      size: 5,
      upload: null,
    });
  });

  it("sends a large paste in pieces, each later one naming the upload the first started", async () => {
    vi.mocked(invoke)
      .mockResolvedValueOnce({ kind: "partial", upload: UPLOAD })
      .mockResolvedValueOnce({ kind: "partial", upload: UPLOAD })
      .mockResolvedValueOnce(done(selection));
    const bytes = new Uint8Array(PASTE_PIECE_BYTES * 2 + 5);
    await stagePastedAttachment(DM, BASE, "\u00e7i\u00e7ek \u{1f338}.png", blobOf(bytes));
    const calls = vi.mocked(invoke).mock.calls;
    expect(calls.map((call) => (call[1] as Uint8Array).length)).toEqual([PASTE_PIECE_BYTES, PASTE_PIECE_BYTES, 5]);
    expect(calls.map((call) => headerOf(call).upload)).toEqual([null, UPLOAD, UPLOAD]);
    expect(headerOf(calls[0])).toMatchObject({
      target: { kind: "dm", peerAccountId: PEER_ID }, fileName: "\u00e7i\u00e7ek \u{1f338}.png", size: bytes.length,
      base: { selectionToken: SELECTION_TOKEN, generation: 2 },
    });
  });

  it("sends the base as its token and generation only, whatever else the caller's object holds", async () => {
    vi.mocked(invoke).mockResolvedValue(done(selection));
    const wide = { ...BASE, files: [], expiresAtMs: "1" } as AttachmentBase;
    await stagePastedAttachment(DM, wide, "a.txt", blobOf(new Uint8Array([1])));
    expect(headerOf(vi.mocked(invoke).mock.calls[0]).base).toEqual({ selectionToken: SELECTION_TOKEN, generation: 2 });
  });

  it("refuses an answer that is no progress, or a paste the backend never finished", async () => {
    vi.mocked(invoke).mockResolvedValue({ kind: "partial", upload: "not hex" });
    await expect(stagePastedAttachment(DM, null, "a.txt", blobOf(new Uint8Array([1, 2])))).rejects.toThrow();
    vi.mocked(invoke).mockResolvedValue({ kind: "partial", upload: UPLOAD });
    await expect(stagePastedAttachment(DM, null, "a.txt", blobOf(new Uint8Array([1, 2])))).rejects.toThrow();
  });
  it("refuses a malformed target or base before anything is sent", async () => {
    const bytes = blobOf(new Uint8Array([1]));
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
    const error = await stagePastedAttachment(DM, null, "a.txt", blobOf(new Uint8Array([1]))).catch(
      (caught: unknown) => caught,
    );
    expect(commandErrorCode(error)).toBe("space_attachment_paste_too_large");
  });

  it("rejects an answer that is no selection", async () => {
    vi.mocked(invoke).mockResolvedValue(done({ ...selection, extra: true }));
    await expect(stagePastedAttachment(DM, null, "a.txt", blobOf(new Uint8Array([1])))).rejects.toThrow();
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
      dropId: null,
      paths: ["C:\\Users\\Deniz\\report.pdf"],
    });
    await addDroppedAttachments(DM, null, ["C:\\a.txt", "C:\\b.txt"]);
    expect(invoke).toHaveBeenLastCalledWith("add_dropped_dm_attachments", {
      peerAccountId: PEER_ID,
      base: null,
      dropId: null,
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

describe("dropped files by a WebView2 grant", () => {
  const DROP_ID = "ab".repeat(16);

  it("names only the drop id, no paths, for a Space channel and a DM", async () => {
    vi.mocked(invoke).mockResolvedValue(selection);
    await addDroppedAttachmentsByGrant(SPACE, BASE, DROP_ID);
    expect(invoke).toHaveBeenLastCalledWith("add_dropped_space_attachments", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      base: BASE,
      dropId: DROP_ID,
      paths: null,
    });
    await addDroppedAttachmentsByGrant(DM, null, DROP_ID);
    expect(invoke).toHaveBeenLastCalledWith("add_dropped_dm_attachments", {
      peerAccountId: PEER_ID,
      base: null,
      dropId: DROP_ID,
      paths: null,
    });
  });

  it("refuses a malformed drop id before anything is sent", async () => {
    await expect(addDroppedAttachmentsByGrant(DM, null, "short")).rejects.toThrow();
    await expect(addDroppedAttachmentsByGrant(DM, null, "zz".repeat(16))).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });
});
