/** Only IPC codes cross into presentation/state. Never stringify an error or its payload. */
const CODE = /^[a-z][a-z0-9]*(?:_[a-z0-9]+)*$/;

export function safeCommandErrorCode(value: unknown): string {
  return typeof value === "string" && value.length <= 128 && CODE.test(value)
    ? value
    : "backend_unavailable";
}

export function commandErrorCode(error: unknown): string {
  // Legacy string rejections are codes only when they use the command-code vocabulary.
  // A structured {code} or a presentation argument can also carry a future bare-word code.
  if (typeof error === "string") return error.includes("_") || error === "unsupported"
    ? safeCommandErrorCode(error) : "backend_unavailable";
  if (typeof error === "object" && error !== null) {
    // Reading a foreign object must not invoke a getter or call toString.
    try {
      const descriptor = Object.getOwnPropertyDescriptor(error, "code");
      if (descriptor && "value" in descriptor) return safeCommandErrorCode(descriptor.value);
    } catch { /* A foreign proxy is not an IPC error. */ }
  }
  return "backend_unavailable";
}

export function commandErrorNumber(error: unknown, field: "entry" | "retryAtMs" | "retryAfterMs"): number | null {
  if (typeof error !== "object" || error === null) return null;
  try {
    const descriptor = Object.getOwnPropertyDescriptor(error, field);
    const value: unknown = descriptor && "value" in descriptor ? descriptor.value : null;
    return typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? value : null;
  } catch { return null; }
}

/** Internal validation prose stays available to developers, never to the UI. */
export class BridgeValidationError extends Error {
  readonly code = "bridge_validation_failed";
}

export class BridgeValidationRangeError extends RangeError {
  readonly code = "bridge_validation_failed";
}
