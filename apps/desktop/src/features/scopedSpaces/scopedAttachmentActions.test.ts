import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  discardSpaceAttachmentSelection,
  pickSpaceAttachments,
  removeSpaceAttachmentSelectionFile,
  type SpaceAttachmentSelection,
} from "../../bridge/backend";
import { scopedChannelMessages } from "../../bridge/scopedMessagesBridge";
import { scopedSendAttachments } from "../../bridge/scopedAttachmentsBridge";

import {
  discardScopedAttachmentSelection,
  isScopedAttachmentSelectionAbsent,
  pickScopedAttachments,
  removeScopedAttachmentFile,
  sendScopedAttachmentsAction,
} from "./scopedAttachmentActions";
import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

// Keeps the real error helpers (`commandErrorCode` is re-exported through
// `scopedValidation`) and replaces only the three picker commands.
vi.mock("../../bridge/backend", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../bridge/backend")>()),
  pickSpaceAttachments: vi.fn(),
  removeSpaceAttachmentSelectionFile: vi.fn(),
  discardSpaceAttachmentSelection: vi.fn(),
}));

vi.mock("../../bridge/scopedAttachmentsBridge", () => ({
  scopedSendAttachments: vi.fn(),
}));

vi.mock("../../bridge/scopedMessagesBridge", () => ({
  scopedChannelMessages: vi.fn(),
  scopedMarkChannelRead: vi.fn(),
}));

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);

function selection(token: string, generation: number, fileCount = 2): SpaceAttachmentSelection {
  return {
    selectionToken: token,
    generation,
    expiresAtMs: "9999999999999",
    files: Array.from({ length: fileCount }, (_unused, index) => ({
      fileName: `file-${index}.txt`,
      sizeBytes: "10",
    })),
  };
}

beforeEach(() => {
  vi.mocked(pickSpaceAttachments).mockReset();
  vi.mocked(removeSpaceAttachmentSelectionFile).mockReset();
  vi.mocked(discardSpaceAttachmentSelection).mockReset();
  vi.mocked(scopedSendAttachments).mockReset();
  vi.mocked(scopedChannelMessages).mockReset().mockResolvedValue({ messages: [], nextCursor: null });
});

describe("pickScopedAttachments", () => {
  it("returns the picked selection", async () => {
    const picked = selection("tok-1", 0);
    vi.mocked(pickSpaceAttachments).mockResolvedValue(picked);
    const result = await pickScopedAttachments(SPACE_ID, CHANNEL_ID);
    expect(pickSpaceAttachments).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID);
    expect(result).toEqual({ selection: picked, errorCode: null });
  });

  it("returns a null selection with no error when the user cancels the picker", async () => {
    vi.mocked(pickSpaceAttachments).mockResolvedValue(null);
    const result = await pickScopedAttachments(SPACE_ID, CHANNEL_ID);
    expect(result).toEqual({ selection: null, errorCode: null });
  });

  it("surfaces a bridge failure's error code", async () => {
    vi.mocked(pickSpaceAttachments).mockRejectedValue({ code: "space_attachment_picker_unavailable" });
    const result = await pickScopedAttachments(SPACE_ID, CHANNEL_ID);
    expect(result).toEqual({ selection: null, errorCode: "space_attachment_picker_unavailable" });
  });
});

describe("removeScopedAttachmentFile", () => {
  it("passes the current selection (honoring its generation) and returns the updated one", async () => {
    const current = selection("tok-1", 0, 2);
    const updated = selection("tok-1", 1, 1);
    vi.mocked(removeSpaceAttachmentSelectionFile).mockResolvedValue({ selection: updated });
    const result = await removeScopedAttachmentFile(SPACE_ID, CHANNEL_ID, current, 0);
    expect(removeSpaceAttachmentSelectionFile).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID, current, 0);
    expect(result).toEqual({ selection: updated, errorCode: null });
  });

  it("on a confirmed-gone failure, drops the selection", async () => {
    const current = selection("tok-1", 0);
    vi.mocked(removeSpaceAttachmentSelectionFile).mockRejectedValue({
      code: "space_attachment_selection_expired",
    });
    const result = await removeScopedAttachmentFile(SPACE_ID, CHANNEL_ID, current, 0);
    expect(result).toEqual({ selection: null, errorCode: "space_attachment_selection_expired" });
  });

  it("on any other failure, keeps the selection unchanged", async () => {
    const current = selection("tok-1", 0);
    vi.mocked(removeSpaceAttachmentSelectionFile).mockRejectedValue({ code: "backend_unavailable" });
    const result = await removeScopedAttachmentFile(SPACE_ID, CHANNEL_ID, current, 0);
    expect(result).toEqual({ selection: current, errorCode: "backend_unavailable" });
  });
});

describe("discardScopedAttachmentSelection", () => {
  it("clears the selection once the backend confirms it discarded", async () => {
    const current = selection("tok-1", 0);
    vi.mocked(discardSpaceAttachmentSelection).mockResolvedValue({ discarded: true });
    const result = await discardScopedAttachmentSelection(SPACE_ID, CHANNEL_ID, current);
    expect(result).toEqual({ selection: null, errorCode: null });
  });

  it("keeps the selection when the backend reports it was not actually discarded", async () => {
    const current = selection("tok-1", 0);
    vi.mocked(discardSpaceAttachmentSelection).mockResolvedValue({ discarded: false });
    const result = await discardScopedAttachmentSelection(SPACE_ID, CHANNEL_ID, current);
    expect(result).toEqual({ selection: current, errorCode: "backend_unavailable" });
  });
});

describe("sendScopedAttachmentsAction", () => {
  it("builds the selection ref from exactly the selection passed in and clears on success", async () => {
    const store = createScopedSpaceQueryStore();
    const sent = selection("tok-1", 1, 1);
    vi.mocked(scopedSendAttachments).mockResolvedValue({
      messageId: "m".repeat(64),
      operationId: "o".repeat(64),
    });
    const result = await sendScopedAttachmentsAction(store, SPACE_ID, CHANNEL_ID, "caption", sent);
    expect(scopedSendAttachments).toHaveBeenCalledWith(
      SPACE_ID,
      CHANNEL_ID,
      "caption",
      { selectionToken: "tok-1", generation: 1 },
      null,
      [],
      [],
      null,
      false,
      [],
    );
    expect(result).toEqual({ ok: true });
  });

  it("sends an answer with the create operation id of the message it answers (test round 1, T20)", async () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedSendAttachments).mockResolvedValue({
      messageId: "m".repeat(64),
      operationId: "o".repeat(64),
    });
    const answered = "9".repeat(64);
    await sendScopedAttachmentsAction(store, SPACE_ID, CHANNEL_ID, "look", selection("tok-1", 1, 1), answered);
    expect(scopedSendAttachments).toHaveBeenCalledWith(
      SPACE_ID,
      CHANNEL_ID,
      "look",
      { selectionToken: "tok-1", generation: 1 },
      answered,
      [],
      [],
      null,
      false,
      [],
    );
  });

  it("allows a null caption for an attachment-only message", async () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedSendAttachments).mockResolvedValue({
      messageId: "m".repeat(64),
      operationId: "o".repeat(64),
    });
    await sendScopedAttachmentsAction(store, SPACE_ID, CHANNEL_ID, null, selection("tok-1", 0, 1));
    expect(scopedSendAttachments).toHaveBeenCalledWith(
      SPACE_ID,
      CHANNEL_ID,
      null,
      expect.objectContaining({ selectionToken: "tok-1" }),
      null,
      [],
      [],
      null,
      false,
      [],
    );
  });

  it("passes the mentions the picker picked to the send, as a text send does (FE-03)", async () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedSendAttachments).mockResolvedValue({
      messageId: "m".repeat(64),
      operationId: "o".repeat(64),
    });
    const mentioned = "9".repeat(64);
    await sendScopedAttachmentsAction(
      store, SPACE_ID, CHANNEL_ID, "look @someone", selection("tok-1", 0, 1), null, [mentioned],
    );
    expect(scopedSendAttachments).toHaveBeenCalledWith(
      SPACE_ID,
      CHANNEL_ID,
      "look @someone",
      { selectionToken: "tok-1", generation: 0 },
      null,
      [mentioned],
      [],
      null,
      false,
      [],
    );
  });

  it("on failure, reports the error and whether the selection is confirmed gone", async () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedSendAttachments).mockRejectedValue({ code: "scoped_no_channel_access" });
    const result = await sendScopedAttachmentsAction(store, SPACE_ID, CHANNEL_ID, "hi", selection("tok-1", 0));
    expect(result).toEqual({ ok: false, errorCode: "scoped_no_channel_access", selectionGone: false });
  });

  it("marks the selection gone for an expired/invalid selection failure", async () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedSendAttachments).mockRejectedValue({ code: "space_attachment_selection_expired" });
    const result = await sendScopedAttachmentsAction(store, SPACE_ID, CHANNEL_ID, "hi", selection("tok-1", 0));
    expect(result).toEqual({
      ok: false,
      errorCode: "space_attachment_selection_expired",
      selectionGone: true,
    });
  });
});

describe("attach -> remove -> send (the composer's own full sequence)", () => {
  it("passes the post-removal selection ref to send, and a successful send needs no local cleanup", async () => {
    const store = createScopedSpaceQueryStore();

    // 1. Attach: the picker returns two files.
    const picked = selection("tok-1", 0, 2);
    vi.mocked(pickSpaceAttachments).mockResolvedValue(picked);
    const pickOutcome = await pickScopedAttachments(SPACE_ID, CHANNEL_ID);
    const pickedSelection = pickOutcome.selection;
    expect(pickedSelection).toEqual(picked);
    if (pickedSelection === null) throw new Error("expected pick to return a selection");

    // 2. Remove: dropping file 0 bumps the generation and shrinks the file list.
    const afterRemoval = selection("tok-1", 1, 1);
    vi.mocked(removeSpaceAttachmentSelectionFile).mockResolvedValue({ selection: afterRemoval });
    const removeOutcome = await removeScopedAttachmentFile(SPACE_ID, CHANNEL_ID, pickedSelection, 0);
    const remainingSelection = removeOutcome.selection;
    expect(remainingSelection).toEqual(afterRemoval);
    if (remainingSelection === null) throw new Error("expected one file to remain after removal");

    // 3. Send: must reference the *post-removal* selection (generation 1),
    // never the original one the picker returned (generation 0).
    vi.mocked(scopedSendAttachments).mockResolvedValue({
      messageId: "m".repeat(64),
      operationId: "o".repeat(64),
    });
    const sendOutcome = await sendScopedAttachmentsAction(
      store,
      SPACE_ID,
      CHANNEL_ID,
      "caption",
      remainingSelection,
    );
    expect(scopedSendAttachments).toHaveBeenCalledWith(
      SPACE_ID,
      CHANNEL_ID,
      "caption",
      { selectionToken: "tok-1", generation: 1 },
      null,
      [],
      [],
      null,
      false,
      [],
    );
    expect(sendOutcome).toEqual({ ok: true });
  });

  it("a failed send is not itself confirmed gone, so the caller keeps offering the selection back", async () => {
    const afterRemoval = selection("tok-1", 1, 1);
    vi.mocked(scopedSendAttachments).mockRejectedValue({ code: "scoped_network_unavailable" });
    const store = createScopedSpaceQueryStore();
    const sendOutcome = await sendScopedAttachmentsAction(store, SPACE_ID, CHANNEL_ID, "caption", afterRemoval);
    expect(sendOutcome.ok).toBe(false);
    if (!sendOutcome.ok) {
      expect(sendOutcome.selectionGone).toBe(false);
      expect(isScopedAttachmentSelectionAbsent(sendOutcome.errorCode)).toBe(false);
      // The composer's own contract: on this failure it does not clear
      // `selection` from local state, so the exact same `afterRemoval`
      // object remains what a retry would send.
    }
  });
});
