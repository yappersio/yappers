export const UI_LAYOUT_SCHEMA_VERSION = 4;
export const UI_LAYOUT_PREVIOUS_SCHEMA_VERSION = 3;

// Maximum Messages fixture is ~196 KiB; cap leaves ~188 KiB for bounded Dock
// data and rejects every larger serialized document before hydration.
export const UI_LAYOUT_MAX_BYTES = 384 * 1024;
export const UI_LAYOUT_MAX_ENTITY_REFS = 512;
export const UI_LAYOUT_MAX_FOLDERS = 64;
export const UI_LAYOUT_MAX_ID_BYTES = 256;
export const UI_LAYOUT_MAX_FOLDER_LABEL_GRAPHEMES = 64;
export const UI_LAYOUT_MAX_FOLDER_LABEL_BYTES = 256;

export const UI_LAYOUT_MAX_CANVASES = 12;
export const UI_LAYOUT_MAX_CANVAS_NAME_GRAPHEMES = 48;
export const UI_LAYOUT_MAX_CANVAS_NAME_BYTES = 192;
export const UI_LAYOUT_MAX_PANELS_PER_CANVAS = 16;
export const UI_LAYOUT_MAX_TREE_DEPTH = 8;
export const UI_LAYOUT_MAX_AXIS_CHILDREN = 8;
export const UI_LAYOUT_MAX_TREE_NODES = 31;
export const UI_LAYOUT_MAX_LOCAL_ID_BYTES = 96;
export const UI_LAYOUT_MAX_MANAGED_ASSETS = 64;
export const UI_LAYOUT_MAX_SPACE_CHANNEL_PREFERENCES = 128;

export const MANAGED_IMAGE_MAX_SOURCE_BYTES = 12 * 1024 * 1024;
export const MANAGED_IMAGE_MAX_SOURCE_DIMENSION = 8_192;
export const MANAGED_IMAGE_MAX_SOURCE_PIXELS = 32_000_000;
export const MANAGED_IMAGE_MAX_OUTPUT_DIMENSION = 2_560;
export const MANAGED_IMAGE_MAX_OUTPUT_BYTES = 6 * 1024 * 1024;
export const MANAGED_IMAGE_THUMBNAIL_DIMENSION = 320;
export const MANAGED_IMAGE_MAX_THUMBNAIL_BYTES = 256 * 1024;
export const MANAGED_IMAGE_DECODE_TIMEOUT_MS = 10_000;

export const UI_LAYOUT_WEIGHT_TOLERANCE = 1e-6;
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
