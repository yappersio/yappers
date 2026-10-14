import { describe, expect, it } from "vitest";
import { BridgeValidationError, BridgeValidationRangeError, commandErrorCode, commandErrorNumber, safeCommandErrorCode } from "./commandErrors";

describe("command error boundary", () => {
  it("preserves stable object and string codes, including future backend codes", () => {
    for (const code of ["scoped_rejected", "app_password_wrong", "update_disk", "audio_failed", "future_command_error"]) {
      expect(commandErrorCode({ code, message: "Rust Debug { secret: 123 }" })).toBe(code);
      expect(commandErrorCode(code)).toBe(code);
    }
    expect(commandErrorCode({ code: "future" })).toBe("future");
    expect(commandErrorCode("gone")).toBe("backend_unavailable");
  });

  it("keeps the established fallback code and never stringifies raw errors or values", () => {
    const secret = "seed phrase C:\\private\\data: StoreError(SqliteFailure(5))";
    const values = [new Error(secret), secret, null, undefined, [], 123, { message: secret },
      { code: 1 }, { code: secret }, { code: "StoreUnavailable" }, { code: "x".repeat(129) },
      { code: { toString() { throw new Error("must not run"); } } },
      Object.create({ code: "scoped_rejected" }),
      Object.defineProperty({}, "code", { get() { throw new Error("must not run"); } }),
      new Proxy({}, { getOwnPropertyDescriptor() { throw new Error("must not run"); } }),
    ];
    for (const value of values) expect(commandErrorCode(value)).toBe("backend_unavailable");
  });

  it("keeps internal bridge validation prose behind one stable detail code", () => {
    const error = new BridgeValidationError("Response field accountId is invalid");
    expect(error).toBeInstanceOf(Error);
    expect(error.message).toBe("Response field accountId is invalid");
    expect(commandErrorCode(error)).toBe("bridge_validation_failed");
    expect(commandErrorCode(new BridgeValidationRangeError("generation is not a u64"))).toBe("bridge_validation_failed");
  });

  it("retains valid retry deadlines and list positions without trusting coercions or getters", () => {
    expect(commandErrorNumber({ retryAtMs: 123 }, "retryAtMs")).toBe(123);
    expect(commandErrorNumber({ entry: 0 }, "entry")).toBe(0);
    for (const entry of [-1, 1.5, NaN, Infinity, "1", Number.MAX_SAFE_INTEGER + 1]) {
      expect(commandErrorNumber({ entry }, "entry")).toBeNull();
    }
    expect(commandErrorNumber(Object.defineProperty({}, "entry", { get() { throw new Error("must not run"); } }), "entry")).toBeNull();
  });

  it("does not turn enum names, prose, paths or control characters into detail codes", () => {
    for (const value of ["ScopedError::Rejected", "DeviceUnavailable", "a\nb", "a b", "a/b", "a.b", "a-b", "a_", "_a", ""]) {
      expect(safeCommandErrorCode(value)).toBe("backend_unavailable");
    }
  });
});
