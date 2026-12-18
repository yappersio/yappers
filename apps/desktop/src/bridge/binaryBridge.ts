// Binary invoke bodies with a small JSON metadata header (`src-tauri/src/ipc_binary.rs`).
// Desktop WebViews send one raw `Uint8Array`: a big-endian u32 header length, the UTF-8 JSON
// metadata and the bytes. Mobile WebViews without a raw invoke body send the same metadata object
// with a top-level base64 `data` string. Bytes never become JSON number arrays.

import { invoke } from "@tauri-apps/api/core";

import { isMobileRuntime } from "../shared/platform/mobileRuntime";
import { encodeBase64 } from "./base64";
import { BridgeValidationError } from "./commandErrors";

/** Matches the host's metadata header bound. */
export const BINARY_METADATA_MAX_BYTES = 256 * 1024;

/** The raw desktop envelope: four-byte big-endian metadata length, metadata UTF-8, then bytes. */
export function encodeBinaryEnvelope(meta: Record<string, unknown>, bytes: Uint8Array): Uint8Array {
  const header = new TextEncoder().encode(JSON.stringify(meta));
  if (header.byteLength > BINARY_METADATA_MAX_BYTES) {
    throw new BridgeValidationError("Binary request metadata is too large");
  }
  const body = new Uint8Array(4 + header.byteLength + bytes.byteLength);
  new DataView(body.buffer).setUint32(0, header.byteLength, false);
  body.set(header, 4);
  body.set(bytes, 4 + header.byteLength);
  return body;
}

/** Sends metadata and bytes to a command that accepts the binary request shapes. */
export function invokeBinary<T>(
  command: string,
  meta: Record<string, unknown>,
  bytes: Uint8Array,
): Promise<T> {
  const body = isMobileRuntime() ? { ...meta, data: encodeBase64(bytes) } : encodeBinaryEnvelope(meta, bytes);
  return invoke<T>(command, body);
}
