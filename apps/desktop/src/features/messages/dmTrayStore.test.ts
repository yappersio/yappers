import { describe, expect, it, vi } from "vitest";

import type { SpaceAttachmentSelection } from "../../bridge/backend";
import { ATTACHMENT_MAX_FILE_BYTES } from "../../shared/ui/viewer/trayModel";

import { createDmTray, type DmTrayDependencies, type DmTrayTarget } from "./dmTrayStore";

const AIKO: DmTrayTarget = { accountId: "a".repeat(64), peerAccountId: "b".repeat(64) };
const KENJI: DmTrayTarget = { accountId: "a".repeat(64), peerAccountId: "c".repeat(64) };
const NOW = 1_700_000_000_000;

function selection(
  names: readonly string[],
  overrides: Partial<SpaceAttachmentSelection> = {},
): SpaceAttachmentSelection {
  return {
    selectionToken: `token-${names.join("+")}`,
    files: names.map((fileName) => ({ fileName, sizeBytes: "2000" })),
    expiresAtMs: String(NOW + 600_000),
    generation: 0,
    ...overrides,
  };
}

/** A promise the test settles by hand. */
function manual<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((resolveIt, rejectIt) => {
    resolve = resolveIt;
    reject = rejectIt;
  });
  return { promise, resolve, reject };
}

function tray() {
  const dependencies = {
    pick: vi.fn<DmTrayDependencies["pick"]>(),
    remove: vi.fn<DmTrayDependencies["remove"]>(),
    discard: vi.fn<DmTrayDependencies["discard"]>().mockResolvedValue({ discarded: true }),
  };
  const controller = createDmTray({ ...dependencies, now: () => NOW });
  const of = (target: DmTrayTarget = AIKO) =>
    controller.store.getState().trays[`${target.accountId}:${target.peerAccountId}`];
  return { controller, dependencies, of };
}

describe("picking files for a DM", () => {
  it("holds the picked files for the conversation, and the work shows while the picker is open", async () => {
    const { controller, dependencies, of } = tray();
    const picker = manual<SpaceAttachmentSelection | null>();
    dependencies.pick.mockReturnValue(picker.promise);
    const picking = controller.pick(AIKO);
    expect(of()?.work).toEqual({ kind: "picking" });
    picker.resolve(selection(["a.pdf", "b.png"]));
    await picking;
    expect(of()).toMatchObject({ work: null, errorCode: null });
    expect(of()?.selection?.files.map((file) => file.fileName)).toEqual(["a.pdf", "b.png"]);
    expect(dependencies.pick).toHaveBeenCalledWith(AIKO.peerAccountId);
  });

  it("changes nothing when the reader closes the picker", async () => {
    const { controller, dependencies, of } = tray();
    dependencies.pick.mockResolvedValue(null);
    await controller.pick(AIKO);
    expect(of()).toBeUndefined();
  });

  it("keeps the files already held and shows the picker's failure", async () => {
    const { controller, dependencies, of } = tray();
    dependencies.pick.mockResolvedValueOnce(selection(["a.pdf"]));
    await controller.pick(AIKO);
    dependencies.pick.mockRejectedValueOnce({ code: "space_attachment_picker_unavailable" });
    await controller.pick(AIKO);
    expect(of()?.selection?.files).toHaveLength(1);
    expect(of()?.errorCode).toBe("space_attachment_picker_unavailable");
    dependencies.pick.mockResolvedValueOnce(null);
    await controller.pick(AIKO);
    expect(of()?.errorCode).toBeNull();
  });

  it("opens one picker for a double click", async () => {
    const { controller, dependencies } = tray();
    const picker = manual<SpaceAttachmentSelection | null>();
    dependencies.pick.mockReturnValue(picker.promise);
    const first = controller.pick(AIKO);
    await controller.pick(AIKO);
    expect(dependencies.pick).toHaveBeenCalledTimes(1);
    picker.resolve(null);
    await first;
  });

  it("replaces the files held by a new pick and lets the backend drop the old selection", async () => {
    const { controller, dependencies, of } = tray();
    dependencies.pick.mockResolvedValueOnce(selection(["old.pdf"]));
    await controller.pick(AIKO);
    dependencies.pick.mockResolvedValueOnce(selection(["new.pdf"]));
    await controller.pick(AIKO);
    expect(of()?.selection?.files.map((file) => file.fileName)).toEqual(["new.pdf"]);
    expect(dependencies.discard).toHaveBeenCalledWith(AIKO.peerAccountId, "token-old.pdf");
  });

  it("keeps each conversation's files apart", async () => {
    const { controller, dependencies, of } = tray();
    dependencies.pick.mockResolvedValueOnce(selection(["for-aiko.pdf"]));
    await controller.pick(AIKO);
    expect(of(KENJI)).toBeUndefined();
    dependencies.pick.mockResolvedValueOnce(selection(["for-kenji.pdf"]));
    await controller.pick(KENJI);
    expect(of()?.selection?.files[0]?.fileName).toBe("for-aiko.pdf");
    expect(of(KENJI)?.selection?.files[0]?.fileName).toBe("for-kenji.pdf");
  });
});

describe("removing a picked file", () => {
  it("waits for the backend, then shows the shorter selection it answered", async () => {
    const { controller, dependencies, of } = tray();
    dependencies.pick.mockResolvedValue(selection(["a.pdf", "b.png", "c.txt"]));
    await controller.pick(AIKO);
    const answer = manual<SpaceAttachmentSelection | null>();
    dependencies.remove.mockReturnValue(answer.promise);
    const removing = controller.remove(AIKO, 1);
    // Nothing is shown removed before the backend says so.
    expect(of()?.selection?.files).toHaveLength(3);
    expect(of()?.work).toEqual({ kind: "removing", index: 1 });
    answer.resolve(selection(["a.pdf", "c.txt"], { generation: 1 }));
    await removing;
    expect(of()?.selection?.files.map((file) => file.fileName)).toEqual(["a.pdf", "c.txt"]);
    expect(of()?.selection?.generation).toBe(1);
    expect(of()?.work).toBeNull();
  });

  it("empties the tray when the last file goes", async () => {
    const { controller, dependencies, of } = tray();
    dependencies.pick.mockResolvedValue(selection(["only.pdf"]));
    await controller.pick(AIKO);
    dependencies.remove.mockResolvedValue(null);
    await controller.remove(AIKO, 0);
    expect(of()).toBeUndefined();
  });

  it("keeps the files and says why when the backend refuses, but empties a selection it let go of", async () => {
    const { controller, dependencies, of } = tray();
    dependencies.pick.mockResolvedValue(selection(["a.pdf", "b.png"]));
    await controller.pick(AIKO);
    dependencies.remove.mockRejectedValueOnce({ code: "dm_attachment_internal" });
    await controller.remove(AIKO, 0);
    expect(of()?.selection?.files).toHaveLength(2);
    expect(of()?.errorCode).toBe("dm_attachment_internal");

    dependencies.remove.mockRejectedValueOnce({ code: "space_attachment_selection_expired" });
    await controller.remove(AIKO, 0);
    expect(of()?.selection).toBeNull();
    expect(of()?.errorCode).toBe("space_attachment_selection_expired");
  });

  it("removes one file at a time, and ignores a file that is not there", async () => {
    const { controller, dependencies } = tray();
    dependencies.pick.mockResolvedValue(selection(["a.pdf", "b.png"]));
    await controller.pick(AIKO);
    const answer = manual<SpaceAttachmentSelection | null>();
    dependencies.remove.mockReturnValue(answer.promise);
    const first = controller.remove(AIKO, 0);
    await controller.remove(AIKO, 1);
    await controller.remove(AIKO, 5);
    await controller.remove(AIKO, -1);
    expect(dependencies.remove).toHaveBeenCalledTimes(1);
    answer.resolve(selection(["b.png"], { generation: 1 }));
    await first;
    await controller.remove(KENJI, 0);
    expect(dependencies.remove).toHaveBeenCalledTimes(1);
  });
});

describe("clearing the tray", () => {
  it("lets the backend drop the selection, then empties the tray", async () => {
    const { controller, dependencies, of } = tray();
    dependencies.pick.mockResolvedValue(selection(["a.pdf", "b.png"]));
    await controller.pick(AIKO);
    const clearing = controller.clear(AIKO);
    expect(of()?.work).toEqual({ kind: "clearing" });
    await clearing;
    expect(dependencies.discard).toHaveBeenCalledWith(AIKO.peerAccountId, "token-a.pdf+b.png");
    expect(of()).toBeUndefined();
  });

  it("keeps the files when the backend fails, and empties a selection it no longer knows", async () => {
    const { controller, dependencies, of } = tray();
    dependencies.pick.mockResolvedValue(selection(["a.pdf", "b.png"]));
    await controller.pick(AIKO);
    dependencies.discard.mockRejectedValueOnce({ code: "dm_attachment_internal" });
    await controller.clear(AIKO);
    expect(of()?.selection?.files).toHaveLength(2);
    expect(of()?.errorCode).toBe("dm_attachment_internal");
    dependencies.discard.mockRejectedValueOnce({ code: "space_attachment_selection_invalid" });
    await controller.clear(AIKO);
    expect(of()?.selection).toBeNull();
  });
});

describe("taking the files for a send", () => {
  it("hands over the backend's reference and the names, and empties the tray without discarding", async () => {
    const { controller, dependencies, of } = tray();
    dependencies.pick.mockResolvedValue(selection(["a.pdf", "b.png"], { generation: 3 }));
    await controller.pick(AIKO);
    const taken = controller.takeForSend(AIKO);
    expect(taken).toEqual({
      kind: "ready",
      files: {
        selection: { selectionToken: "token-a.pdf+b.png", generation: 3 },
        files: [
          { fileName: "a.pdf", sizeBytes: 2000 },
          { fileName: "b.png", sizeBytes: 2000 },
        ],
      },
    });
    expect(of()).toBeUndefined();
    // The send consumes the selection; a discard here would break it.
    expect(dependencies.discard).not.toHaveBeenCalled();
    expect(controller.takeForSend(AIKO)).toEqual({ kind: "none" });
  });

  it("waits while a removal runs, then hands over the shorter selection with its new generation (a file removed mid-send)", async () => {
    const { controller, dependencies } = tray();
    dependencies.pick.mockResolvedValue(selection(["a.pdf", "b.png"]));
    await controller.pick(AIKO);
    const answer = manual<SpaceAttachmentSelection | null>();
    dependencies.remove.mockReturnValue(answer.promise);
    const removing = controller.remove(AIKO, 0);
    expect(controller.takeForSend(AIKO)).toEqual({ kind: "busy" });
    answer.resolve(selection(["b.png"], { generation: 1 }));
    await removing;
    const taken = controller.takeForSend(AIKO);
    expect(taken).toMatchObject({
      kind: "ready",
      files: { selection: { generation: 1 }, files: [{ fileName: "b.png" }] },
    });
  });

  it("does not take files while the picker is open", async () => {
    const { controller, dependencies } = tray();
    dependencies.pick.mockResolvedValueOnce(selection(["a.pdf"]));
    await controller.pick(AIKO);
    const picker = manual<SpaceAttachmentSelection | null>();
    dependencies.pick.mockReturnValueOnce(picker.promise);
    const picking = controller.pick(AIKO);
    expect(controller.takeForSend(AIKO)).toEqual({ kind: "busy" });
    picker.resolve(null);
    await picking;
  });

  it("empties an expired selection with its reason instead of sending files the backend dropped", async () => {
    const { controller, dependencies, of } = tray();
    dependencies.pick.mockResolvedValue(selection(["a.pdf"], { expiresAtMs: String(NOW - 1) }));
    await controller.pick(AIKO);
    expect(controller.takeForSend(AIKO)).toEqual({ kind: "expired" });
    expect(of()).toEqual({ selection: null, work: null, errorCode: "space_attachment_selection_expired" });
    expect(dependencies.discard).toHaveBeenCalledWith(AIKO.peerAccountId, "token-a.pdf");
  });

  it("keeps files the send would refuse in the tray, marked", async () => {
    const { controller, dependencies, of } = tray();
    dependencies.pick.mockResolvedValue({
      ...selection(["empty.txt", "huge.mov"]),
      files: [
        { fileName: "empty.txt", sizeBytes: "0" },
        { fileName: "huge.mov", sizeBytes: String(ATTACHMENT_MAX_FILE_BYTES + 1) },
      ],
    });
    await controller.pick(AIKO);
    expect(controller.takeForSend(AIKO)).toEqual({ kind: "unsendable" });
    expect(of()?.selection?.files).toHaveLength(2);
  });

  it("takes nothing from a conversation with no files", () => {
    const { controller } = tray();
    expect(controller.takeForSend(KENJI)).toEqual({ kind: "none" });
  });
});
