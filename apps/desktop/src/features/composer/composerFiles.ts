// How pasted and dropped files reach a composer's tray (test round 1, X4 and B4). The backend owns
// the selection the tray shows (names and sizes only reach the UI), so a file joins it through a
// staging command that answers with the selection as it stands: `adopt` is the tray's way to take
// that answer. A Space composer and a DM's tray (`dmTrayStore.ts`) each implement it as one piece
// of tray work, so a double paste, a paste during a removal or a drop while a picker is open is
// refused with a notice, never run beside the other. Nothing here shows anything: it says how it
// went, and the composer words that.

import type { SpaceAttachmentSelection } from "../../bridge/backend";
import {
  addDroppedAttachments,
  addDroppedAttachmentsByGrant,
  ATTACHMENT_MAX_FILES,
  PASTE_MAX_BYTES,
  stagePastedAttachment,
  type AttachmentBase,
  type FilesTarget,
} from "../../bridge/composerAttachmentsBridge";

import { commandErrorCode } from "../../bridge/commandErrors";
import { pastedFileName, type PastedFileFacts } from "./pasteModel";
import { windowsFileDropTransport, type FileDropTransport } from "./windowsFileDrop";

/** How one piece of tray work went: it ran and the tray took its answer, another was running, or it failed. */
export type AdoptOutcome = "added" | "busy" | "failed";

/**
 * A tray that takes a staging command's answer. `stage` gets the selection the tray holds when its
 * turn comes (null when empty) and answers with the selection to hold instead; a failure it throws
 * is the tray's to show. `busy` means another piece of work ran already and nothing was started.
 */
export type Adopt = (
  stage: (held: SpaceAttachmentSelection | null) => Promise<SpaceAttachmentSelection | null>,
) => Promise<AdoptOutcome>;

/** A tray as the adder sees it. */
export interface FileAdder {
  target: FilesTarget;
  /** How many files the tray holds now. */
  held(): number;
  adopt: Adopt;
}

/** A file to paste: its facts, and the Blob whose pieces are read one at a time. */
export interface PastedSource extends PastedFileFacts {
  content: Blob;
}

/**
 * How adding files went. `refused` carries the code of the backend's own refusal, said before
 * anything was sent (`space_attachment_paste_too_large`, `space_attachment_paste_invalid`,
 * `space_attachment_selection_full`); `failed` was said by the tray already.
 */
export type AddOutcome =
  | { kind: "added" }
  | { kind: "busy" }
  | { kind: "failed" }
  | { kind: "refused"; code: string };

function baseOf(selection: SpaceAttachmentSelection | null): AttachmentBase | null {
  return selection === null ? null : { selectionToken: selection.selectionToken, generation: selection.generation };
}

/** Whether `count` more files fit beside what the tray holds (the backend checks again). */
function fits(adder: FileAdder, count: number): boolean {
  return adder.held() + count <= ATTACHMENT_MAX_FILES;
}

/** The refusal every source shares: empty, over the attachment content bound, or too many. */
function refusedFiles(files: readonly PastedFileFacts[], adder: FileAdder): AddOutcome | null {
  if (files.length === 0) return { kind: "refused", code: "space_attachment_paste_invalid" };
  if (files.some((file) => file.size <= 0)) {
    return { kind: "refused", code: "space_attachment_paste_invalid" };
  }
  if (files.some((file) => file.size > PASTE_MAX_BYTES)) {
    return { kind: "refused", code: "space_attachment_paste_too_large" };
  }
  if (!fits(adder, files.length)) {
    return { kind: "refused", code: "space_attachment_selection_full" };
  }
  return null;
}

/**
 * Copies `files` to the tray, one staging call each, in order, as one piece of tray work. All of
 * them were checked first, so a paste lands whole or not at all (bar a failure part-way, which
 * keeps the files that landed and refuses with its code). A busy tray takes none.
 */
async function stageSources(files: readonly PastedSource[], adder: FileAdder, drop?: {
  files: readonly File[];
  transport: FileDropTransport | null;
  progress?: DropProgress;
}): Promise<AddOutcome> {
  // One piece of tray work for the whole paste or pick: a tray that just finished one file is still
  // "busy" until it re-renders, so a call per file took only the first of several picked files.
  let stopped: string | null = null;
  const outcome = await adder.adopt(async (held) => {
    const progress = drop?.progress;
    if (drop) {
      progress?.update(drop.files[0]!.name);
      const start = performance.now();
      const grant = await drop.transport?.begin(drop.files).catch(() => null);
      console.info("Drop grant ms", performance.now() - start, grant ? "paths" : "staging");
      if (progress?.signal.aborted) return held;
      if (grant) {
        progress?.update(drop.files[0]!.name, undefined, true);
        return addDroppedAttachmentsByGrant(adder.target, baseOf(held), grant);
      }
    }
    let current = held;
    for (const file of files) {
      try {
        if (progress?.signal.aborted) break;
        const name = pastedFileName(file);
        progress?.update(name, 0);
        current = await stagePastedAttachment(adder.target, baseOf(current), name, file.content, progress);
      } catch (error) {
        if (progress?.signal.aborted) break;
        // The first file failing is the tray's to show; after that, the files that landed stay.
        if (current === held) throw error;
        stopped = commandErrorCode(error);
        break;
      }
    }
    return current;
  });
  if (outcome !== "added") return { kind: outcome };
  return stopped === null ? { kind: "added" } : { kind: "refused", code: stopped };
}

export interface DropProgress {
  signal: AbortSignal;
  update(name: string, fraction?: number, committing?: boolean): void;
}

/**
 * Adds pasted or picked files to the tray, one staging call each, in order, as one piece of tray
 * work. All of them are checked first: an empty file, one over the attachment content bound
 * (`PASTE_MAX_BYTES`) or more than the tray has room for refuses the whole paste, so a paste lands
 * whole or not at all (bar a failure part-way, which keeps the files that landed and refuses with
 * its code). A busy tray takes none.
 */
export async function addPastedFiles(files: readonly PastedSource[], adder: FileAdder): Promise<AddOutcome> {
  const refused = refusedFiles(files, adder);
  if (refused !== null) return refused;
  return stageSources(files, adder);
}

/**
 * Adds `File`s dropped on the page. On Windows WebView2 the files are first handed to the host
 * (`windowsFileDropTransport`), whose real paths join the tray with no copy; if that API or its
 * grant is missing within the short timeout, their bytes are streamed to staging as in round 2.
 * macOS/Linux have no such host and go straight to staging.
 */
export async function addDroppedBrowserFiles(
  files: readonly File[],
  adder: FileAdder,
  transport: FileDropTransport | null = windowsFileDropTransport(),
  progress?: DropProgress,
): Promise<AddOutcome> {
  const refused = refusedFiles(files, adder);
  if (refused !== null) return refused;
  return stageSources(files.map(browserFileSource), adder, { files, transport, progress });
}

/** Adds the files the operating system dropped, by path, as one piece of tray work. */
export async function addDroppedFiles(paths: readonly string[], adder: FileAdder): Promise<AddOutcome> {
  if (paths.length === 0) return { kind: "refused", code: "space_attachment_source_unavailable" };
  if (!fits(adder, paths.length)) return { kind: "refused", code: "space_attachment_selection_full" };
  const outcome = await adder.adopt((held) => addDroppedAttachments(adder.target, baseOf(held), paths));
  return outcome === "added" ? { kind: "added" } : { kind: outcome };
}

/** A text as a file to paste: `name` holds its UTF-8 bytes. */
export function textFileSource(text: string, name: string): PastedSource {
  const content = new Blob([text], { type: "text/plain" });
  return { name, type: "text/plain", size: content.size, content };
}

/** A clipboard or dropped file as a source to paste: its Blob is read piece by piece. */
export function browserFileSource(file: File): PastedSource {
  return { name: file.name, type: file.type, size: file.size, content: file };
}
