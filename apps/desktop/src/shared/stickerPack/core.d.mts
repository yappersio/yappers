// Types for core.mjs, the sticker pack maker core shared by the website and the app.

export type ImageKind = "png" | "apng" | "jpeg" | "gif" | "webp" | "svg";
export interface Sniffed {
  kind: ImageKind | null;
  animated: boolean;
  width: number | null;
  height: number | null;
}
export interface PackSticker {
  file: string;
  bytes: Uint8Array;
  title: string;
  emoji: string[];
  animated: boolean;
}
export interface PackInput {
  title: string;
  author: string;
  license: string;
  cover: string;
  stickers: PackSticker[];
}
export interface PackProblem {
  where: "pack" | number;
  field: string;
  code: string;
}
export interface PackManifest {
  version: 1;
  id: string;
  title: string;
  author: string;
  license: string;
  cover?: string;
  stickers: { file: string; title?: string; emoji?: string[] }[];
}
export type AppManifestError =
  | "sticker_pack_too_large"
  | "sticker_pack_not_a_pack"
  | "sticker_pack_newer_version"
  | "sticker_pack_unsafe";

export declare const LIMITS: Readonly<{
  manifestBytes: number;
  imageBytes: number;
  stickers: number;
  textBytes: number;
  emoji: number;
  emojiBytes: number;
  packBytes: number;
  dimension: number;
  maxSide: number;
  rasterBytes: number;
  idChars: number;
}>;
export declare const LICENSES: readonly string[];
export declare function utf8Length(text: string): number;
export declare function cleanText(value: string): string | null;
export declare function parseEmoji(value: string): string[];
export declare function slugify(text: string, fallback: string, max?: number): string;
export declare function fileName(title: string, index: number, extension: string, taken: Set<string>): string;
export declare function safeFilePath(file: string): boolean;
export declare function sniff(bytes: Uint8Array): Sniffed;
export declare function plan(
  bytes: Uint8Array,
): { action: "keep"; extension: "gif" | "webp" } | { action: "rasterize" } | { action: "refuse"; code: "type" | "apng" | "too_large" };
export declare function fitRect(width: number, height: number, size?: number): { x: number; y: number; w: number; h: number; size: number };
export declare function rasterizeStill(image: CanvasImageSource & { width: number; height: number }, doc: Document): Promise<Uint8Array>;
export declare function buildManifest(input: PackInput): { problems: PackProblem[]; manifest: PackManifest | null; id: string };
export declare function appReadsManifest(bytes: Uint8Array | string): AppManifestError | null;
export declare function crc32(bytes: Uint8Array): number;
export declare function zip(entries: { name: string; bytes: Uint8Array }[], date?: Date): Uint8Array;
export declare function exportPack(
  input: PackInput,
): { problems: PackProblem[]; id: string; manifest: PackManifest | null; zip: Uint8Array | null };
