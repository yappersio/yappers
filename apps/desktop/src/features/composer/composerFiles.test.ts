import { beforeEach, describe, expect, it, vi } from "vitest";

import type { SpaceAttachmentSelection } from "../../bridge/backend";
import {
  addDroppedAttachments,
  addDroppedAttachmentsByGrant,
  ATTACHMENT_MAX_FILES,
  PASTE_MAX_BYTES,
  stagePastedAttachment,
  type FilesTarget,
} from "../../bridge/composerAttachmentsBridge";

import {
  addDroppedBrowserFiles,
  addDroppedFiles,
  addPastedFiles,
  textFileSource,
  type Adopt,
  type FileAdder,
  type PastedSource,
} from "./composerFiles";

vi.mock("../../bridge/composerAttachmentsBridge", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../bridge/composerAttachmentsBridge")>()),
  stagePastedAttachment: vi.fn(),
  addDroppedAttachments: vi.fn(),
  addDroppedAttachmentsByGrant: vi.fn(),
}));

const TARGET: FilesTarget = { kind: "dm", peerAccountId: "1".repeat(64) };
const TOKEN = `${"B".repeat(42)}A`;

function selection(names: readonly string[], generation: number): SpaceAttachmentSelection {
  return {
    selectionToken: TOKEN,
    files: names.map((fileName) => ({ fileName, sizeBytes: "10" })),
    expiresAtMs: "1800000000000",
    generation,
  };
}

function source(name: string, size = 10): PastedSource {
  return { name, type: "image/png", size, content: new Blob([]) };
}

function droppedFile(name = "film.mp4", size = 100 * 1_048_576): File {
  return { name, type: "video/mp4", size } as File;
}

/** A tray of its own: what it holds, and one piece of work at a time as the real ones. */
function tray(initial: SpaceAttachmentSelection | null = null) {
  let held = initial;
  let running = false;
  let works = 0;
  const adopt: Adopt = async (stage) => {
    if (running) return "busy";
    running = true;
    works += 1;
    try {
      held = await stage(held);
      return "added";
    } catch {
      return "failed";
    } finally {
      running = false;
    }
  };
  const adder: FileAdder = { target: TARGET, held: () => held?.files.length ?? 0, adopt };
  return { adder, held: () => held, works: () => works };
}

beforeEach(() => {
  vi.mocked(stagePastedAttachment).mockReset();
  vi.mocked(addDroppedAttachments).mockReset();
  vi.mocked(addDroppedAttachmentsByGrant).mockReset();
});

describe("pasting files into the tray", () => {
  it("stages each file in turn, each on the selection the one before answered with", async () => {
    vi.mocked(stagePastedAttachment)
      .mockResolvedValueOnce(selection(["a.png"], 0))
      .mockResolvedValueOnce(selection(["a.png", "b.png"], 1));
    const { adder, held, works } = tray();
    await expect(addPastedFiles([source("a.png"), source("b.png")], adder)).resolves.toEqual({ kind: "added" });
    // Both files are one piece of tray work: a tray re-renders between pieces, so a second piece
    // right after the first would find it still busy.
    expect(works()).toBe(1);
    const calls = vi.mocked(stagePastedAttachment).mock.calls;
    expect(calls.map((call) => [call[2], call[1]])).toEqual([
      ["a.png", null],
      ["b.png", { selectionToken: TOKEN, generation: 0 }],
    ]);
    expect(held()?.files.map((file) => file.fileName)).toEqual(["a.png", "b.png"]);
  });

  it("takes a hundred-mebibyte file, and refuses one over the attachment content bound", async () => {
    vi.mocked(stagePastedAttachment).mockResolvedValue(selection(["film.mp4"], 0));
    const { adder } = tray();
    await expect(addPastedFiles([source("film.mp4", 100 * 1_048_576)], adder)).resolves.toEqual({
      kind: "added",
    });
    await expect(
      addPastedFiles([source("too-big.mp4", PASTE_MAX_BYTES + 1)], adder),
    ).resolves.toEqual({ kind: "refused", code: "space_attachment_paste_too_large" });
  });

  it("names a file the clipboard gave no name", async () => {
    vi.mocked(stagePastedAttachment).mockResolvedValue(selection(["image.png"], 0));
    const { adder } = tray();
    await addPastedFiles([{ ...source(""), name: "" }], adder);
    expect(vi.mocked(stagePastedAttachment).mock.calls[0]?.[2]).toBe("image.png");
  });

  it("refuses an empty file, a file over the attachment bound or too many files, whole", async () => {
    const { adder } = tray(selection(["1", "2", "3", "4", "5", "6"], 3));
    await expect(addPastedFiles([source("a.png", 0)], adder)).resolves.toEqual({
      kind: "refused",
      code: "space_attachment_paste_invalid",
    });
    await expect(addPastedFiles([source("a.png"), source("big.png", PASTE_MAX_BYTES + 1)], adder)).resolves.toEqual({
      kind: "refused",
      code: "space_attachment_paste_too_large",
    });
    await expect(addPastedFiles([source("a"), source("b"), source("c")], adder)).resolves.toEqual({
      kind: "refused",
      code: "space_attachment_selection_full",
    });
    await expect(addPastedFiles([], adder)).resolves.toEqual({
      kind: "refused",
      code: "space_attachment_paste_invalid",
    });
    // Two more still fit the eight.
    vi.mocked(stagePastedAttachment).mockResolvedValue(selection(["1", "2", "3", "4", "5", "6", "a"], 4));
    await expect(addPastedFiles([source("a")], adder)).resolves.toEqual({ kind: "added" });
    expect(ATTACHMENT_MAX_FILES).toBe(8);
  });

  it("takes nothing while the tray is busy with other work, and stops at a file that fails", async () => {
    let finish: (value: SpaceAttachmentSelection) => void = () => undefined;
    vi.mocked(stagePastedAttachment).mockReturnValueOnce(
      new Promise<SpaceAttachmentSelection>((resolve) => {
        finish = resolve;
      }),
    );
    const { adder, held } = tray();
    const first = addPastedFiles([source("a.png")], adder);
    // A second paste while the first is being staged is a double paste: refused, not run beside it.
    await expect(addPastedFiles([source("b.png")], adder)).resolves.toEqual({ kind: "busy" });
    expect(stagePastedAttachment).toHaveBeenCalledTimes(1);
    finish(selection(["a.png"], 0));
    await expect(first).resolves.toEqual({ kind: "added" });

    vi.mocked(stagePastedAttachment)
      .mockResolvedValueOnce(selection(["a.png", "b.png"], 1))
      .mockRejectedValueOnce({ code: "space_attachment_staging_unavailable" });
    await expect(addPastedFiles([source("b.png"), source("c.png"), source("d.png")], adder)).resolves.toEqual({
      kind: "refused",
      code: "space_attachment_staging_unavailable",
    });
    // The file that landed stays, and the one after the failure was not tried.
    expect(held()?.files.map((file) => file.fileName)).toEqual(["a.png", "b.png"]);
    expect(stagePastedAttachment).toHaveBeenCalledTimes(3);
  });

  it("stages a long text as message.txt with its UTF-8 bytes", async () => {
    vi.mocked(stagePastedAttachment).mockResolvedValue(selection(["message.txt"], 0));
    const { adder } = tray();
    const text = "\u00e7ok uzun bir metin ".repeat(200);
    const file = textFileSource(text, "message.txt");
    expect(file.size).toBe(new TextEncoder().encode(text).length);
    await addPastedFiles([file], adder);
    const call = vi.mocked(stagePastedAttachment).mock.calls[0];
    expect(call?.[2]).toBe("message.txt");
    expect(new TextDecoder().decode(new Uint8Array(await (call?.[3] as Blob).arrayBuffer()))).toBe(text);
  });
});

describe("dropping browser files", () => {
  const GRANT = "ab".repeat(16);

  it("reserves the tray before a grant and cancels without reading bytes", async () => {
    const { adder, held, works } = tray();
    const controller = new AbortController();
    const update = vi.fn();
    const task = addDroppedBrowserFiles([droppedFile()], adder, { begin: async () => GRANT },
      { signal: controller.signal, update });
    expect(works()).toBe(1);
    expect(update).toHaveBeenCalledWith("film.mp4");
    controller.abort();
    await task;
    expect(held()).toBeNull();
    expect(stagePastedAttachment).not.toHaveBeenCalled();
    expect(addDroppedAttachmentsByGrant).not.toHaveBeenCalled();
  });

  it("takes the Windows path grant when the handoff is there, without staging bytes", async () => {
    vi.mocked(addDroppedAttachmentsByGrant).mockResolvedValue(selection(["film.mp4"], 0));
    const { adder } = tray();
    await expect(addDroppedBrowserFiles([droppedFile()], adder, {
      begin: async () => GRANT,
    })).resolves.toEqual({ kind: "added" });
    expect(addDroppedAttachmentsByGrant).toHaveBeenCalledWith(TARGET, null, GRANT);
    expect(stagePastedAttachment).not.toHaveBeenCalled();
  });

  it("stages when there is no WebView2 handoff, or no grant arrives in time", async () => {
    vi.mocked(stagePastedAttachment).mockResolvedValue(selection(["film.mp4"], 0));
    const withoutHost = tray();
    await expect(addDroppedBrowserFiles([droppedFile()], withoutHost.adder, null)).resolves.toEqual({
      kind: "added",
    });
    const timedOut = tray();
    await expect(addDroppedBrowserFiles([droppedFile()], timedOut.adder, {
      begin: async () => null,
    })).resolves.toEqual({ kind: "added" });
    expect(stagePastedAttachment).toHaveBeenCalledTimes(2);
    expect(addDroppedAttachmentsByGrant).not.toHaveBeenCalled();
  });

  it("keeps the refusal of an empty, oversized or over-count drop before choosing a path", async () => {
    vi.mocked(addDroppedAttachmentsByGrant).mockResolvedValue(selection(["film.mp4"], 0));
    const { adder } = tray(selection(["1", "2", "3", "4", "5", "6", "7", "8"], 0));
    await expect(addDroppedBrowserFiles([droppedFile("big.mp4", PASTE_MAX_BYTES + 1)], adder, {
      begin: async () => GRANT,
    })).resolves.toEqual({ kind: "refused", code: "space_attachment_paste_too_large" });
    await expect(addDroppedBrowserFiles([], adder, {
      begin: async () => GRANT,
    })).resolves.toEqual({ kind: "refused", code: "space_attachment_paste_invalid" });
    await expect(addDroppedBrowserFiles([droppedFile()], adder, {
      begin: async () => GRANT,
    })).resolves.toEqual({ kind: "refused", code: "space_attachment_selection_full" });
    expect(addDroppedAttachmentsByGrant).not.toHaveBeenCalled();
  });
});

describe("dropping files on the tray", () => {
  it("names the paths on the selection the tray holds", async () => {
    vi.mocked(addDroppedAttachments).mockResolvedValue(selection(["1", "report.pdf"], 3));
    const { adder, held } = tray(selection(["1"], 2));
    await expect(addDroppedFiles(["C:\\report.pdf"], adder)).resolves.toEqual({ kind: "added" });
    expect(addDroppedAttachments).toHaveBeenCalledWith(
      TARGET,
      { selectionToken: TOKEN, generation: 2 },
      ["C:\\report.pdf"],
    );
    expect(held()?.generation).toBe(3);
  });

  it("refuses more paths than the tray has room for before asking the backend", async () => {
    const { adder } = tray(selection(["1", "2", "3", "4", "5", "6", "7"], 6));
    await expect(addDroppedFiles(["C:\\a", "C:\\b"], adder)).resolves.toEqual({
      kind: "refused",
      code: "space_attachment_selection_full",
    });
    await expect(addDroppedFiles([], adder)).resolves.toEqual({
      kind: "refused",
      code: "space_attachment_source_unavailable",
    });
    expect(addDroppedAttachments).not.toHaveBeenCalled();
  });

  it("reports a busy tray and a failed drop", async () => {
    vi.mocked(addDroppedAttachments).mockRejectedValue({ code: "space_attachment_source_unavailable" });
    const { adder } = tray();
    await expect(addDroppedFiles(["C:\\gone.txt"], adder)).resolves.toEqual({ kind: "failed" });
    let finish: (value: SpaceAttachmentSelection) => void = () => undefined;
    vi.mocked(addDroppedAttachments).mockReturnValueOnce(
      new Promise<SpaceAttachmentSelection>((resolve) => {
        finish = resolve;
      }),
    );
    const running = addDroppedFiles(["C:\\a.txt"], adder);
    await expect(addDroppedFiles(["C:\\b.txt"], adder)).resolves.toEqual({ kind: "busy" });
    finish(selection(["a.txt"], 0));
    await running;
  });
});
