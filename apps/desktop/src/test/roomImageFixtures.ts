// Real webview canvas output for the Space image tests (2026-12-04): the JPEGs Edge 158 encodes,
// and readers of their segments as the backend's allow-list sees them.

import { jpegSegmentAllowed } from "../shared/ui/photo/imageMetadata";

const nodeFs: string = "node:fs";
const { readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL): Uint8Array;
};

/** Real canvas output of Edge 158 (`canvas.toBlob("image/jpeg", 0.9)`): JFIF, an ICC_PROFILE APP2, the tables, the scan. */
export function edgeCanvasJpeg(name: "a" | "b"): Uint8Array<ArrayBuffer> {
  return new Uint8Array(readFileSync(new URL(`../../../../testdata/images/edge-canvas-${name}.jpg`, import.meta.url)));
}

/** `edgeCanvasJpeg(name)` with its ICC_PROFILE APP2 removed: the bytes the Rust tests send as the icon. */
export function edgeCanvasJpegStripped(name: "a" | "b"): Uint8Array<ArrayBuffer> {
  return new Uint8Array(readFileSync(new URL(`../../../../testdata/images/edge-canvas-${name}-stripped.jpg`, import.meta.url)));
}

/** The JPEG markers before the scan, in order. */
export function jpegMarkers(bytes: Uint8Array): number[] {
  const markers: number[] = [];
  let at = 2;
  while (at + 4 <= bytes.length && bytes[at] === 0xff) {
    const marker = bytes[at + 1]!;
    markers.push(marker);
    if (marker === 0xda) break;
    at += 2 + ((bytes[at + 2]! << 8) | bytes[at + 3]!);
  }
  return markers;
}

/** The backend's allow-list, as a reader of the stripped bytes: every segment before the scan passes. */
export function jpegPassesAllowList(bytes: Uint8Array): boolean {
  let at = 2;
  while (at + 4 <= bytes.length && bytes[at] === 0xff) {
    const marker = bytes[at + 1]!;
    const length = (bytes[at + 2]! << 8) | bytes[at + 3]!;
    if (!jpegSegmentAllowed(marker, bytes.subarray(at + 4, at + 2 + length))) return false;
    if (marker === 0xda) return true;
    at += 2 + length;
  }
  return false;
}

