import { describe, expect, it } from "vitest";

import {
  array,
  assertBoolean,
  assertClosedValue,
  assertNonEmptyString,
  assertOptionalScopedCursor,
  assertOptionalScopedId,
  assertOptionalString,
  assertPrefixedLinkText,
  assertSafeCount,
  assertScopedCursor,
  assertScopedId,
  commandErrorCode,
  exactKeys,
  parseScopedOperationResponse,
  parseScopedPermissionList,
  record,
  SCOPED_PERMISSIONS,
  U16_MAX,
  U32_MAX,
} from "./scopedValidation";

const ID_A = "a".repeat(64);
const ID_ZERO = "0".repeat(64);

describe("record/array/exactKeys", () => {
  it("accepts a plain object and rejects arrays, null, and primitives", () => {
    expect(record({ a: 1 }, "x")).toEqual({ a: 1 });
    expect(() => record([1], "x")).toThrow("x is invalid");
    expect(() => record(null, "x")).toThrow("x is invalid");
    expect(() => record("a", "x")).toThrow("x is invalid");
  });

  it("accepts an array and rejects everything else", () => {
    expect(array([1, 2], "x")).toEqual([1, 2]);
    expect(() => array({}, "x")).toThrow("x is invalid");
  });

  it("requires exactly the given keys, no more, no fewer", () => {
    expect(() => exactKeys({ a: 1, b: 2 }, ["a", "b"], "x")).not.toThrow();
    expect(() => exactKeys({ a: 1 }, ["a", "b"], "x")).toThrow("x shape is invalid");
    expect(() => exactKeys({ a: 1, b: 2, c: 3 }, ["a", "b"], "x")).toThrow("x shape is invalid");
    expect(() => exactKeys({ a: 1, c: 2 }, ["a", "b"], "x")).toThrow("x shape is invalid");
  });
});

describe("assertScopedId", () => {
  it("accepts 64-char lowercase hex, including all-zero", () => {
    expect(() => assertScopedId(ID_A, "id")).not.toThrow();
    expect(() => assertScopedId(ID_ZERO, "id")).not.toThrow();
  });

  it.each([
    ["too short", "a".repeat(63)],
    ["too long", "a".repeat(65)],
    ["uppercase", "A".repeat(64)],
    ["non-hex character", `g${"a".repeat(63)}`],
    ["not a string", 12_345],
    ["null", null],
  ])("rejects %s", (_label, value) => {
    expect(() => assertScopedId(value, "id")).toThrow("id is invalid");
  });

  it("assertOptionalScopedId accepts null and rejects a malformed non-null value", () => {
    expect(() => assertOptionalScopedId(null, "id")).not.toThrow();
    expect(() => assertOptionalScopedId(ID_A, "id")).not.toThrow();
    expect(() => assertOptionalScopedId("short", "id")).toThrow("id is invalid");
  });
});

describe("assertScopedCursor", () => {
  it("accepts a non-empty, even-length lowercase hex string of any length", () => {
    expect(() => assertScopedCursor("ab", "cursor")).not.toThrow();
    expect(() => assertScopedCursor("a".repeat(80), "cursor")).not.toThrow();
    expect(() => assertScopedCursor("a".repeat(272), "cursor")).not.toThrow();
  });

  it.each([
    ["empty", ""],
    ["odd length", "abc"],
    ["uppercase", "AB"],
    ["non-hex", "zz"],
    ["not a string", 1],
  ])("rejects %s", (_label, value) => {
    expect(() => assertScopedCursor(value, "cursor")).toThrow("cursor is invalid");
  });

  it("assertOptionalScopedCursor accepts null", () => {
    expect(() => assertOptionalScopedCursor(null, "cursor")).not.toThrow();
    expect(() => assertOptionalScopedCursor("bad", "cursor")).toThrow("cursor is invalid");
  });
});

describe("assertSafeCount", () => {
  it("accepts a non-negative integer within bounds", () => {
    expect(() => assertSafeCount(0, "n")).not.toThrow();
    expect(() => assertSafeCount(U16_MAX, "n", U16_MAX)).not.toThrow();
    expect(() => assertSafeCount(U32_MAX, "n", U32_MAX)).not.toThrow();
    expect(() => assertSafeCount(Number.MAX_SAFE_INTEGER, "n")).not.toThrow();
  });

  it.each([
    ["negative", -1],
    ["fractional", 1.5],
    ["over the given max", U16_MAX + 1],
    ["not a number", "1"],
  ])("rejects %s", (_label, value) => {
    expect(() => assertSafeCount(value, "n", U16_MAX)).toThrow("n is invalid");
  });
});

describe("assertClosedValue", () => {
  it("accepts a member of the allowed set and rejects anything else", () => {
    expect(() => assertClosedValue("open", ["open", "closed"] as const, "state")).not.toThrow();
    expect(() => assertClosedValue("other", ["open", "closed"] as const, "state")).toThrow(
      "state is invalid",
    );
    expect(() => assertClosedValue(1, ["open"] as const, "state")).toThrow("state is invalid");
  });
});

describe("assertBoolean/assertNonEmptyString/assertOptionalString", () => {
  it("assertBoolean rejects a non-boolean", () => {
    expect(() => assertBoolean(true, "b")).not.toThrow();
    expect(() => assertBoolean("true", "b")).toThrow("b is invalid");
  });

  it("assertNonEmptyString rejects empty and non-string", () => {
    expect(() => assertNonEmptyString("x", "s")).not.toThrow();
    expect(() => assertNonEmptyString("", "s")).toThrow("s is invalid");
    expect(() => assertNonEmptyString(null, "s")).toThrow("s is invalid");
  });

  it("assertOptionalString accepts null and empty string, rejects a non-string", () => {
    expect(() => assertOptionalString(null, "s")).not.toThrow();
    expect(() => assertOptionalString("", "s")).not.toThrow();
    expect(() => assertOptionalString(1, "s")).toThrow("s is invalid");
  });
});

describe("assertPrefixedLinkText", () => {
  it("accepts an exact prefix with a base64url body within the bound", () => {
    expect(() =>
      assertPrefixedLinkText("yapinvite1:AbC-9_zZ", "yapinvite1:", 100, "link"),
    ).not.toThrow();
  });

  it.each([
    ["wrong prefix", "yapjoin1:AbC"],
    ["empty body", "yapinvite1:"],
    ["non-base64url character in body", "yapinvite1:AbC+/="],
    ["over the bound", `yapinvite1:${"A".repeat(101)}`],
    ["not a string", 1],
  ])("rejects %s", (_label, value) => {
    expect(() => assertPrefixedLinkText(value, "yapinvite1:", 100, "link")).toThrow(
      "link is invalid",
    );
  });
});

describe("parseScopedOperationResponse", () => {
  it("accepts the exact shape and rejects extra or missing keys", () => {
    expect(parseScopedOperationResponse({ operationId: ID_A })).toEqual({ operationId: ID_A });
    expect(() => parseScopedOperationResponse({})).toThrow();
    expect(() =>
      parseScopedOperationResponse({ operationId: ID_A, extra: true }),
    ).toThrow();
    expect(() => parseScopedOperationResponse({ operationId: "short" })).toThrow();
  });
});

// ADR 0055 plan slice S36b: a permission mask crosses as its names.
describe("SCOPED_PERMISSIONS/parseScopedPermissionList", () => {
  it("names the twenty-seven permissions once each, in ascending order", () => {
    expect(SCOPED_PERMISSIONS).toHaveLength(27);
    expect([...SCOPED_PERMISSIONS].sort()).toEqual([...SCOPED_PERMISSIONS]);
    expect(new Set(SCOPED_PERMISSIONS).size).toBe(27);
  });

  it("accepts known names in ascending order, and the empty list", () => {
    expect(parseScopedPermissionList(["ban", "kick"], "permissions")).toEqual(["ban", "kick"]);
    expect(parseScopedPermissionList([...SCOPED_PERMISSIONS], "permissions")).toEqual([
      ...SCOPED_PERMISSIONS,
    ]);
    expect(parseScopedPermissionList([], "permissions")).toEqual([]);
  });

  it.each([
    ["not an array", "kick"],
    ["unknown name", ["administrator"]],
    ["descending", ["kick", "ban"]],
    ["duplicate", ["kick", "kick"]],
    ["raw mask", [64]],
  ])("rejects %s", (_label, value) => {
    expect(() => parseScopedPermissionList(value, "permissions")).toThrow("permissions is invalid");
  });
});

describe("commandErrorCode re-export", () => {
  it("is backend.ts's own function, reused rather than reimplemented", () => {
    expect(commandErrorCode({ code: "scoped_not_found" })).toBe("scoped_not_found");
    expect(commandErrorCode("not an error object")).toBe("backend_unavailable");
  });
});
