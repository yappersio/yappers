export const UI_LAYOUT_SCHEMA_VERSION = 1;

// Bound device-local Dock and inbox appearance data before hydration.
// Workspace arrangements use their own separate storage namespace.
export const UI_LAYOUT_MAX_BYTES = 384 * 1024;
export const UI_LAYOUT_MAX_ENTITY_REFS = 512;
export const UI_LAYOUT_MAX_FOLDERS = 64;
export const UI_LAYOUT_MAX_ID_BYTES = 256;
export const UI_LAYOUT_MAX_FOLDER_LABEL_GRAPHEMES = 64;
export const UI_LAYOUT_MAX_FOLDER_LABEL_BYTES = 256;

export const UI_LAYOUT_MAX_LOCAL_ID_BYTES = 96;
export const UI_LAYOUT_MAX_MANAGED_ASSETS = 64;
/** Canvases (30) times the windows one canvas may hold (12): the most per-chat layers an account can have. */
export const UI_LAYOUT_MAX_CANVAS_CHATS = 360;

export const MANAGED_IMAGE_MAX_SOURCE_BYTES = 12 * 1024 * 1024;
export const MANAGED_IMAGE_MAX_SOURCE_DIMENSION = 8_192;
export const MANAGED_IMAGE_MAX_SOURCE_PIXELS = 32_000_000;
export const MANAGED_IMAGE_MAX_OUTPUT_DIMENSION = 2_560;
export const MANAGED_IMAGE_MAX_OUTPUT_BYTES = 6 * 1024 * 1024;
export const MANAGED_IMAGE_THUMBNAIL_DIMENSION = 320;
export const MANAGED_IMAGE_MAX_THUMBNAIL_BYTES = 256 * 1024;
export const MANAGED_IMAGE_DECODE_TIMEOUT_MS = 10_000;

export const UI_LAYOUT_MAX_BLUR = 32;
export const UI_LAYOUT_MAX_RADIUS = 32;

export function encodedByteLength(value: string): number {
  return new TextEncoder().encode(value).byteLength;
}

export function countGraphemes(value: string): number {
  return [...new Intl.Segmenter("en", { granularity: "grapheme" }).segment(
    value,
  )].length;
}

export function isLocalLayoutId(input: unknown): input is string {
  return (
    typeof input === "string" &&
    encodedByteLength(input) <= UI_LAYOUT_MAX_LOCAL_ID_BYTES &&
    /^[a-z0-9][a-z0-9-]*$/u.test(input)
  );
}
