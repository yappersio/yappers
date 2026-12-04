/** Types for `preview-files.mjs`, the bytes the preview backend hands to the attachment viewer. */

/** A dusk scene of `width` x `height` (480 x 300 by default), tinted by the file name, as a PNG. */
export function previewPng(fileName: string, width?: number, height?: number): Uint8Array;

/** Three seconds of a soft tone (8-bit mono, 8 kHz) in a WAV container. */
export function previewWav(): Uint8Array;

/** The plaintext the preview command answers for an attachment named `fileName`. */
export function previewFileBytes(fileName: string): ArrayBuffer;

/** The native thumbnail answer for an attachment named `fileName`: raw PNG bytes, or none (empty). */
export function previewThumbnail(fileName: string, bytes: number): ArrayBuffer;
