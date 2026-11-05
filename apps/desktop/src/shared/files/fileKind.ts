// What a file is, for the attachment viewer and the composer tray: decided
// from the claimed media type first, then the extension. Both are another
// member's claims (the sender's app names only a few well-known types and
// sends anything else as `application/octet-stream`), so a claim only picks
// how the bytes are shown, never whether they run: SVG and HTML are always
// shown as source text and are never rendered.

/** How the viewer shows a file. */
export type FileKind = "text" | "code" | "image" | "audio" | "video" | "other";

/** The grammars the code view can colour (the installed `@twinkleplop/*` language packages). */
export type CodeLanguage =
  | "javascript"
  | "typescript"
  | "tsx"
  | "json"
  | "html"
  | "css"
  | "markdown"
  | "bash"
  | "python"
  | "rust"
  | "go"
  | "sql"
  | "yaml"
  | "toml"
  | "diff";

/** The glyph a file's type gets on a card. */
export type FileIcon = "image" | "video" | "audio" | "code" | "text" | "document" | "archive" | "file";

export interface FileKindInfo {
  kind: FileKind;
  /** The grammar of a `code` file; null when no installed grammar fits (plain, with line numbers). */
  language: CodeLanguage | null;
  icon: FileIcon;
}

/** Bidi embedding, override, isolate and mark characters: a name is judged without them. */
const BIDI_CONTROLS = /[\u{61c}\u{200e}\u{200f}\u{202a}-\u{202e}\u{2066}-\u{2069}]/gu;

/**
 * A member's file name as the app shows it or names a control after it: without the bidi controls
 * that could make one extension look like another.
 */
export function displayFileName(fileName: string): string {
  return fileName.replace(BIDI_CONTROLS, "");
}

/** The lower-case extension without its dot, or "" when the name has none. */
export function fileExtension(fileName: string): string {
  const name = displayFileName(fileName);
  const dot = name.lastIndexOf(".");
  const extension = dot > 0 ? name.slice(dot + 1).toLowerCase() : "";
  return /^[a-z0-9]{1,12}$/u.test(extension) ? extension : "";
}

/** One row per family of extensions (space separated). */
const EXTENSION_ROWS: readonly (readonly [FileKind, FileIcon, CodeLanguage | null, string])[] = [
  ["image", "image", null, "png jpg jpeg jpe jfif pjpeg pjp gif webp avif apng bmp ico heic heif tif tiff"],
  ["audio", "audio", null, "mp3 wav ogg oga opus flac m4a aac weba aif aiff"],
  ["video", "video", null, "mp4 m4v webm ogv mov mkv avi"],
  ["code", "code", "javascript", "js mjs cjs"],
  ["code", "code", "typescript", "ts mts cts"],
  ["code", "code", "tsx", "tsx jsx"],
  ["code", "code", "json", "json jsonc geojson webmanifest"],
  ["code", "code", "html", "html htm xhtml xml svg"],
  ["code", "code", "css", "css scss less"],
  ["code", "code", "markdown", "md markdown mdown mkd"],
  ["code", "code", "bash", "sh bash zsh"],
  ["code", "code", "python", "py pyw pyi"],
  ["code", "code", "rust", "rs"],
  ["code", "code", "go", "go"],
  ["code", "code", "sql", "sql"],
  ["code", "code", "yaml", "yaml yml"],
  ["code", "code", "toml", "toml"],
  ["code", "code", "diff", "diff patch"],
  [
    "code",
    "code",
    null,
    "c h cc cpp cxx hpp hxx cs java kt kts swift rb php pl lua r dart scala groovy gradle ex exs erl hs clj ml " +
      "fs vb ps1 psm1 bat cmd vue svelte astro tf proto graphql gql cmake",
  ],
  ["text", "text", null, "txt text log csv tsv ini cfg conf properties srt vtt tex nfo"],
  ["other", "document", null, "pdf doc docx odt rtf pages xls xlsx ods numbers ppt pptx odp key epub"],
  ["other", "archive", null, "zip rar 7z tar gz tgz bz2 xz zst iso dmg"],
];

const EXTENSION_KINDS: Readonly<Partial<Record<string, FileKindInfo>>> = Object.fromEntries(
  EXTENSION_ROWS.flatMap(([kind, icon, language, extensions]) =>
    extensions.split(" ").map((extension) => [extension, { kind, language, icon }] as const),
  ),
);

/** Names with no extension that are still known text or code. */
const NAME_KINDS: Readonly<Partial<Record<string, FileKindInfo>>> = {
  dockerfile: { kind: "code", language: null, icon: "code" },
  makefile: { kind: "code", language: null, icon: "code" },
  readme: { kind: "text", language: null, icon: "text" },
  license: { kind: "text", language: null, icon: "text" },
  changelog: { kind: "text", language: null, icon: "text" },
};

/** Media types that name a grammar outright. */
const MEDIA_CODE_LANGUAGES: Readonly<Partial<Record<string, CodeLanguage>>> = {
  "application/json": "json",
  "application/ld+json": "json",
  "text/json": "json",
  "text/javascript": "javascript",
  "application/javascript": "javascript",
  "application/x-javascript": "javascript",
  "text/ecmascript": "javascript",
  "application/typescript": "typescript",
  "text/typescript": "typescript",
  "text/html": "html",
  "application/xhtml+xml": "html",
  "application/xml": "html",
  "text/xml": "html",
  "image/svg+xml": "html",
  "text/css": "css",
  "text/markdown": "markdown",
  "text/x-markdown": "markdown",
  "application/x-sh": "bash",
  "text/x-shellscript": "bash",
  "text/x-python": "python",
  "text/x-rust": "rust",
  "text/x-go": "go",
  "application/sql": "sql",
  "text/x-sql": "sql",
  "application/yaml": "yaml",
  "application/x-yaml": "yaml",
  "text/yaml": "yaml",
  "text/x-yaml": "yaml",
  "application/toml": "toml",
  "text/x-toml": "toml",
  "text/x-diff": "diff",
  "text/x-patch": "diff",
  "application/x-patch": "diff",
};

const ARCHIVE_MEDIA_TYPES: ReadonlySet<string> = new Set([
  "application/zip",
  "application/x-zip-compressed",
  "application/x-7z-compressed",
  "application/vnd.rar",
  "application/x-rar-compressed",
  "application/gzip",
  "application/x-gzip",
  "application/x-tar",
  "application/x-bzip2",
  "application/x-xz",
  "application/zstd",
]);

const OTHER: FileKindInfo = { kind: "other", language: null, icon: "file" };

function baseName(fileName: string): string {
  return fileName.replace(BIDI_CONTROLS, "").split(/[\\/]/u).pop()?.toLowerCase() ?? "";
}

function fromName(fileName: string): FileKindInfo | null {
  return EXTENSION_KINDS[fileExtension(fileName)] ?? NAME_KINDS[baseName(fileName)] ?? null;
}

function code(language: CodeLanguage | null): FileKindInfo {
  return { kind: "code", language, icon: "code" };
}

function fromMediaType(mediaType: string, fileName: string): FileKindInfo | null {
  const language = MEDIA_CODE_LANGUAGES[mediaType];
  if (language !== undefined) return code(language);
  // The MPEG transport stream type is what most systems call a TypeScript file.
  if (mediaType === "video/mp2t" && ["ts", "mts", "cts"].includes(fileExtension(fileName))) {
    return code("typescript");
  }
  if (mediaType.startsWith("image/")) return { kind: "image", language: null, icon: "image" };
  if (mediaType.startsWith("audio/")) return { kind: "audio", language: null, icon: "audio" };
  if (mediaType.startsWith("video/")) return { kind: "video", language: null, icon: "video" };
  if (ARCHIVE_MEDIA_TYPES.has(mediaType)) return { kind: "other", language: null, icon: "archive" };
  if (mediaType === "application/pdf" || /^application\/(msword|rtf|vnd\.)/u.test(mediaType)) {
    return { kind: "other", language: null, icon: "document" };
  }
  if (mediaType.startsWith("text/")) {
    // Plain text says nothing about the language: a known extension knows more.
    const byName = fromName(fileName);
    if (byName !== null && byName.kind === "code") return byName;
    if (mediaType.startsWith("text/x-")) return code(null);
    return { kind: "text", language: null, icon: "text" };
  }
  return null;
}

/** How to show a file: its media type decides, then its extension; anything unknown is `other`. */
export function detectFileKind(fileName: string, mediaType: string): FileKindInfo {
  const claimed = mediaType.split(";")[0]?.trim().toLowerCase() ?? "";
  return fromMediaType(claimed, fileName) ?? fromName(fileName) ?? OTHER;
}

const EXTENSION_MEDIA_TYPES: Readonly<Partial<Record<string, string>>> = {
  png: "image/png",
  apng: "image/apng",
  jpg: "image/jpeg",
  jpeg: "image/jpeg",
  jpe: "image/jpeg",
  jfif: "image/jpeg",
  pjpeg: "image/jpeg",
  pjp: "image/jpeg",
  gif: "image/gif",
  webp: "image/webp",
  avif: "image/avif",
  bmp: "image/bmp",
  ico: "image/x-icon",
  heic: "image/heic",
  heif: "image/heif",
  tif: "image/tiff",
  tiff: "image/tiff",
  mp3: "audio/mpeg",
  wav: "audio/wav",
  ogg: "audio/ogg",
  oga: "audio/ogg",
  opus: "audio/ogg",
  flac: "audio/flac",
  m4a: "audio/mp4",
  aac: "audio/aac",
  weba: "audio/webm",
  aif: "audio/aiff",
  aiff: "audio/aiff",
  mp4: "video/mp4",
  m4v: "video/mp4",
  webm: "video/webm",
  ogv: "video/ogg",
  mov: "video/quicktime",
  mkv: "video/x-matroska",
  avi: "video/x-msvideo",
};

const MEDIA_KIND_PREFIX: Readonly<Partial<Record<FileKind, string>>> = {
  image: "image/",
  audio: "audio/",
  video: "video/",
};

/**
 * The media type a preview Blob carries: the claimed type while it belongs to
 * the file's kind, else (a mislabelled or missing claim) the extension's type,
 * else none. SVG is never labelled as an image.
 */
export function previewBlobType(fileName: string, mediaType: string, kind: FileKind): string {
  const prefix = MEDIA_KIND_PREFIX[kind];
  if (prefix === undefined) return "application/octet-stream";
  const claimed = mediaType.split(";")[0]?.trim().toLowerCase() ?? "";
  if (claimed.startsWith(prefix) && claimed !== "image/svg+xml") return claimed;
  return EXTENSION_MEDIA_TYPES[fileExtension(fileName)] ?? "application/octet-stream";
}
