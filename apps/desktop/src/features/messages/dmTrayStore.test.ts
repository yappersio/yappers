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

  it("takes a selection a Yapp staged for sendToChat into an empty tray", () => {
    const { controller, dependencies, of } = tray();
    const staged = selection(["app.txt"], { generation: 2 });
    expect(controller.adoptExternal(AIKO, staged)).toBe(true);
    expect(of()?.selection).toEqual(staged);
    expect(dependencies.discard).not.toHaveBeenCalled();
  });

  it("a Yapp draft does not replace the reader picked files", async () => {
    const { controller, dependencies, of } = tray();
    dependencies.pick.mockResolvedValueOnce(selection(["report.pdf"]));
    await controller.pick(AIKO);
    const staged = selection(["app.txt"], { generation: 2 });
    expect(controller.adoptExternal(AIKO, staged)).toBe(false);
    expect(of()?.selection?.files.map((file) => file.fileName)).toEqual(["report.pdf"]);
    // The Yapp's staged file is let go; the reader's stays.
    expect(dependencies.discard).toHaveBeenCalledWith(AIKO.peerAccountId, "token-app.txt");
    expect(dependencies.discard).not.toHaveBeenCalledWith(AIKO.peerAccountId, "token-report.pdf");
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

describe("adopting the selection a staging command answers with (test round 1, wave 4)", () => {
  it("holds what the command answers, given the selection the tray holds then", async () => {
    const { controller, dependencies, of } = tray();
    dependencies.pick.mockResolvedValue(selection(["a.pdf"]));
    await controller.pick(AIKO);
    const stage = vi.fn(async (held: SpaceAttachmentSelection | null) =>
      selection(["a.pdf", "image.png"], { generation: (held?.generation ?? -1) + 1 }),
    );
    await expect(controller.adopt(AIKO, stage)).resolves.toBe("added");
    expect(stage.mock.calls[0]?.[0]?.files.map((file) => file.fileName)).toEqual(["a.pdf"]);
    expect(of()).toMatchObject({ work: null, errorCode: null });
    expect(of()?.selection?.files.map((file) => file.fileName)).toEqual(["a.pdf", "image.png"]);
    expect(of()?.selection?.generation).toBe(1);
  });

  it("starts the tray's selection when it holds none", async () => {
    const { controller, of } = tray();
    const stage = vi.fn(async (held: SpaceAttachmentSelection | null) => {
      expect(held).toBeNull();
      return selection(["message.txt"]);
    });
    await expect(controller.adopt(AIKO, stage)).resolves.toBe("added");
    expect(of()?.selection?.files[0]?.fileName).toBe("message.txt");
  });

  it("shows the work while the command runs, and blocks a send, a removal and another addition", async () => {
    const { controller, dependencies, of } = tray();
    dependencies.pick.mockResolvedValue(selection(["a.pdf", "b.png"]));
    await controller.pick(AIKO);
    const answer = manual<SpaceAttachmentSelection>();
    const adopting = controller.adopt(AIKO, () => answer.promise);
    expect(of()?.work).toEqual({ kind: "adding" });
    expect(controller.takeForSend(AIKO)).toEqual({ kind: "busy" });
    // A double paste: the second is refused and its command never runs.
    const second = vi.fn(async () => selection(["never"]));
    await expect(controller.adopt(AIKO, second)).resolves.toBe("busy");
    expect(second).not.toHaveBeenCalled();
    await controller.remove(AIKO, 0);
    expect(dependencies.remove).not.toHaveBeenCalled();
    answer.resolve(selection(["a.pdf", "b.png", "c.png"], { generation: 1 }));
    await expect(adopting).resolves.toBe("added");
    expect(of()?.selection?.files).toHaveLength(3);
  });

  it("keeps the files held and shows why when the command fails", async () => {
    const { controller, dependencies, of } = tray();
    dependencies.pick.mockResolvedValue(selection(["a.pdf"]));
    await controller.pick(AIKO);
    await expect(
      controller.adopt(AIKO, () => Promise.reject({ code: "space_attachment_paste_too_large" })),
    ).resolves.toBe("failed");
    expect(of()?.selection?.files.map((file) => file.fileName)).toEqual(["a.pdf"]);
    expect(of()?.errorCode).toBe("space_attachment_paste_too_large");
    expect(of()?.work).toBeNull();
    // The next action clears the note.
    await controller.adopt(AIKO, async () => selection(["a.pdf", "b.png"], { generation: 1 }));
    expect(of()?.errorCode).toBeNull();
  });

  it("empties the tray when the backend says the selection is gone", async () => {
    const { controller, dependencies, of } = tray();
    dependencies.pick.mockResolvedValue(selection(["a.pdf"]));
    await controller.pick(AIKO);
    await expect(
      controller.adopt(AIKO, () => Promise.reject({ code: "space_attachment_selection_expired" })),
    ).resolves.toBe("failed");
    expect(of()).toEqual({ selection: null, work: null, errorCode: "space_attachment_selection_expired" });
  });

  it("keeps each conversation's tray apart", async () => {
    const { controller, of } = tray();
    await controller.adopt(AIKO, async () => selection(["for-aiko.txt"]));
    expect(of(KENJI)).toBeUndefined();
    await controller.adopt(KENJI, async () => selection(["for-kenji.txt"]));
    expect(of()?.selection?.files[0]?.fileName).toBe("for-aiko.txt");
    expect(of(KENJI)?.selection?.files[0]?.fileName).toBe("for-kenji.txt");
  });
});

it("keeps session-only files visible until native acceptance and retains them after failure", async () => {
  const { controller, dependencies, of } = tray();
  const selected = selection(["photo.png"]);
  dependencies.pick.mockResolvedValue(selected); await controller.pick(AIKO);
  const first = manual<void>();
  const sending = controller.send(AIKO, selected, () => first.promise);
  expect(of()?.selection).toBe(selected);
  expect(of()?.work?.kind).toBe("sending");
  expect(await controller.send(AIKO, selected, async () => {})).toBe(false);
  first.reject({ code: "send_failed" });
  expect(await sending).toBe(false);
  expect(of()?.selection).toBe(selected);
  expect(of()?.work).toBeNull();
  expect(await controller.send(AIKO, selected, async () => {})).toBe(true);
  expect(of()?.selection ?? null).toBeNull();
});

describe("sending the selection that was checked", () => {
  it("sends nothing when files were added, replaced or removed since, and keeps the tray", async () => {
    const { controller, dependencies, of } = tray();
    const checked = selection(["a.pdf"]);
    dependencies.pick.mockResolvedValueOnce(checked);
    await controller.pick(AIKO);
    const grown = { ...selection(["a.pdf", "secret.png"]), selectionToken: checked.selectionToken, generation: 1 };
    await controller.adopt(AIKO, async () => grown);
    const send = vi.fn(async () => undefined);
    expect(await controller.send(AIKO, checked, send)).toBe(false);
    dependencies.pick.mockResolvedValueOnce(selection(["other.pdf"]));
    await controller.pick(AIKO);
    expect(await controller.send(AIKO, grown, send)).toBe(false);
    expect(send).not.toHaveBeenCalled();
    expect(of()).toMatchObject({ work: null, errorCode: null, selection: { selectionToken: "token-other.pdf" } });
    // Send again looks at what is there now.
    expect(await controller.send(AIKO, of()!.selection!, send)).toBe(true);
    expect(send).toHaveBeenCalledExactlyOnceWith({
      selection: { selectionToken: "token-other.pdf", generation: 0 },
      files: [{ fileName: "other.pdf", sizeBytes: 2000 }],
    });
  });
});

describe("forgetting a tray", () => {
  it("empties it at once and frees the selection, and leaves the other conversations alone", async () => {
    const { controller, dependencies, of } = tray();
    dependencies.pick.mockResolvedValueOnce(selection(["a.pdf"]));
    await controller.pick(AIKO);
    dependencies.pick.mockResolvedValueOnce(selection(["b.pdf"]));
    await controller.pick(KENJI);
    controller.forget(AIKO);
    expect(of()).toBeUndefined();
    expect(of(KENJI)?.selection?.files).toHaveLength(1);
    expect(dependencies.discard).toHaveBeenCalledExactlyOnceWith(AIKO.peerAccountId, "token-a.pdf");
  });

  it("frees what a late picker, import or removal answers with, and holds none of it", async () => {
    const late = selection(["late.pdf"]);
    for (const begin of ["pick", "adopt", "remove"] as const) {
      const { controller, dependencies, of } = tray();
      const answer = manual<SpaceAttachmentSelection | null>();
      dependencies.pick.mockResolvedValueOnce(selection(["a.pdf", "b.pdf"]));
      await controller.pick(AIKO);
      dependencies.pick.mockReturnValue(answer.promise);
      dependencies.remove.mockReturnValue(answer.promise);
      const work = begin === "pick" ? controller.pick(AIKO)
        : begin === "remove" ? controller.remove(AIKO, 0) : controller.adopt(AIKO, () => answer.promise);
      controller.forget(AIKO);
      answer.resolve(late);
      await work;
      expect(of(), begin).toBeUndefined();
      expect(dependencies.discard, begin).toHaveBeenCalledWith(AIKO.peerAccountId, "token-late.pdf");
    }
  });

  it("does not take a newer pick's files for the late answer's", async () => {
    const { controller, dependencies, of } = tray();
    const answer = manual<SpaceAttachmentSelection | null>();
    dependencies.pick.mockReturnValueOnce(answer.promise);
    const first = controller.pick(AIKO);
    controller.forget(AIKO);
    dependencies.pick.mockResolvedValueOnce(selection(["new.pdf"]));
    await controller.pick(AIKO);
    answer.resolve(selection(["late.pdf"]));
    await first;
    expect(of()?.selection?.selectionToken).toBe("token-new.pdf");
    expect(dependencies.discard).toHaveBeenCalledExactlyOnceWith(AIKO.peerAccountId, "token-late.pdf");
  });

  it("lets files already on their way go out, and frees them when the send fails", async () => {
    for (const fails of [false, true]) {
      const { controller, dependencies, of } = tray();
      const held = selection(["a.pdf"]);
      dependencies.pick.mockResolvedValueOnce(held);
      await controller.pick(AIKO);
      const sent = manual<void>();
      const sending = controller.send(AIKO, held, () => sent.promise);
      controller.forget(AIKO);
      expect(of()).toBeUndefined();
      expect(dependencies.discard).not.toHaveBeenCalled();
      if (fails) sent.reject({ code: "send_failed" });
      else sent.resolve();
      expect(await sending).toBe(!fails);
      expect(of()).toBeUndefined();
      expect(dependencies.discard).toHaveBeenCalledTimes(fails ? 1 : 0);
    }
  });
});
