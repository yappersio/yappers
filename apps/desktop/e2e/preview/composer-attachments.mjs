// Pasted and dropped files for the preview (test round 1, wave 4, the composer lane): what
// `stage_pasted_attachment` (by its target's kind), `add_dropped_space_attachments` and
// `add_dropped_dm_attachments` do to a selection, over the selection maps `scoped-messages.mjs` and
// `dm-files-backend.mjs` keep for their pickers. Like the picker's mock, no file is ever read or
// written: a paste is measured by its byte length, a dropped path by its last part. The refusals
// are the backend's (`composer_attachments.rs`): a stale generation, a full tray, an empty or
// oversized paste, a path that is no absolute file.

const MAX_FILES = 8;
/** `hub_app::SCOPED_ATTACHMENT_MAX_FILE_BYTES`, the attachment content bound. */
const PASTE_MAX_BYTES = 1_048_576 * 65_536 - 366;
/** A selection lives this long after it last changed (the backend's is ten minutes). */
const LIFETIME_MS = 10 * 60_000;

function refuse(code) {
  throw { code };
}


/** A file name safe as the backend makes one (no folders, no reserved characters). */
function cleanName(name) {
  const cleaned = String(name)
    .replace(/[\\/:*?"<>|\u0000-\u001f]/gu, "_")
    .replace(/[. ]+$/u, "")
    .trim();
  return cleaned.length === 0 ? "attachment" : cleaned.slice(0, 255);
}

const uploads = new Map();

/**
 * The real command, `stage_pasted_attachment`, takes a paste in pieces: each piece's bytes as the
 * raw body and its header (`x-yappers-paste`, base64 of JSON) naming the target, the whole size and
 * the upload the first piece started. `stage` adds the whole paste (the arguments the mocks below
 * read, with `size`) once its last piece came; until then a piece answers which upload it joined.
 */
export function stagePastedPiece(bytes, options, stage) {
  const header = options?.headers?.["x-yappers-paste"];
  if (typeof header !== "string") refuse("space_attachment_paste_invalid");
  const binary = atob(header);
  const piece = JSON.parse(new TextDecoder().decode(Uint8Array.from(binary, (character) => character.charCodeAt(0))));
  const upload = piece.upload ?? crypto.randomUUID().replaceAll("-", "");
  const received = (uploads.get(upload) ?? 0) + (bytes?.byteLength ?? 0);
  if (received < piece.size) {
    uploads.set(upload, received);
    return { kind: "partial", upload };
  }
  uploads.delete(upload);
  const selection = stage({ ...piece.target, base: piece.base, fileName: piece.fileName, size: received });
  return Promise.resolve(selection).then((value) => ({ kind: "done", selection: value }));
}
/** The file a paste of `size` bytes named `fileName` becomes. */
export function pastedFile(args) {
  const size = args.size;
  if (!Number.isSafeInteger(size) || size <= 0) refuse("space_attachment_paste_invalid");
  if (size > PASTE_MAX_BYTES) refuse("space_attachment_paste_too_large");
  return { fileName: cleanName(args.fileName), sizeBytes: String(size) };
}

/** A size for a dropped file the preview cannot read: stable per name, from 2 KiB to about 3 MiB. */
function sizeOf(name) {
  let hash = 7;
  for (const character of name) hash = (hash * 31 + character.codePointAt(0)) % 1_000_003;
  return 2_048 + (hash % 3_000) * 1_009;
}

/** The files at dropped `paths`: each must be absolute and name a file (not end in a separator). */
export function droppedFiles(paths) {
  if (!Array.isArray(paths) || paths.length === 0) refuse("space_attachment_source_unavailable");
  if (paths.length > MAX_FILES) refuse("space_attachment_selection_full");
  return paths.map((path) => {
    const absolute = typeof path === "string" && (/^[A-Za-z]:[\\/]/u.test(path) || path.startsWith("/"));
    if (!absolute || /[\\/]$/u.test(path)) refuse("space_attachment_source_unavailable");
    const name = cleanName(path.split(/[\\/]/u).pop() ?? "");
    return { fileName: name, sizeBytes: String(sizeOf(name)) };
  });
}

/**
 * Adds `files` to the selection `base` names (`{ selectionToken, generation }`), or starts one with
 * `create(files)` when `base` is null. `isBound(selection)` says whether a selection belongs to the
 * target the command names.
 */
export function addToSelection({ selections, base, isBound, create, files }) {
  if (base === null || base === undefined) {
    if (files.length > MAX_FILES) refuse("space_attachment_selection_full");
    return create(files);
  }
  const selection = selections.get(base.selectionToken);
  if (selection === undefined || !isBound(selection) || selection.generation !== base.generation) {
    refuse("space_attachment_selection_invalid");
  }
  if (Number(selection.expiresAtMs) <= Date.now()) {
    selections.delete(selection.selectionToken);
    refuse("space_attachment_selection_expired");
  }
  if (selection.files.length + files.length > MAX_FILES) refuse("space_attachment_selection_full");
  selection.files.push(...files);
  selection.generation += 1;
  selection.expiresAtMs = String(Date.now() + LIFETIME_MS);
  return selection;
}
