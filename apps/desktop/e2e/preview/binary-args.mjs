// Decodes the preview backends' binary invoke bodies (`src/bridge/binaryBridge.ts`): a raw
// metadata+bytes envelope on desktop, or a base64 `data` string on mobile WebViews.

function payload(meta, bytes) {
  const decoded = { ...meta, bundle: bytes, bytes };
  if (meta.request !== null && typeof meta.request === "object" && !Array.isArray(meta.request)) {
    decoded.request = { ...meta.request, bundle: bytes };
  }
  return decoded;
}

export function decodeBinaryArgs(args) {
  let raw = args;
  if (raw instanceof ArrayBuffer) raw = new Uint8Array(raw);
  if (ArrayBuffer.isView(raw) && !(raw instanceof DataView)) {
    const bytes = new Uint8Array(raw.buffer, raw.byteOffset, raw.byteLength);
    if (bytes.byteLength >= 4) {
      const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
      const length = view.getUint32(0, false);
      if (length <= bytes.byteLength - 4) {
        const meta = JSON.parse(new TextDecoder().decode(bytes.subarray(4, 4 + length)));
        return payload(meta, bytes.subarray(4 + length));
      }
    }
  }
  if (raw !== null && typeof raw === "object" && typeof raw.data === "string") {
    const binary = atob(raw.data);
    const bytes = Uint8Array.from(binary, (character) => character.charCodeAt(0));
    const { data: _data, ...meta } = raw;
    return payload(meta, bytes);
  }
  return args;
}
