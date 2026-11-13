import { describe, expect, it } from "vitest";

import { peekRecoverySource, setRecoverySource, takeRecoverySource } from "./recoverySource";

describe("the recovery source chosen with the words", () => {
  it("stays for the restore gate and the restore owner, and is taken once", () => {
    setRecoverySource("a".repeat(64), "file");
    expect(peekRecoverySource("a".repeat(64))).toBe("file");
    expect(peekRecoverySource("b".repeat(64))).toBeNull();
    expect(takeRecoverySource("b".repeat(64))).toBeNull();
    expect(takeRecoverySource("a".repeat(64))).toBe("file");
    expect(takeRecoverySource("a".repeat(64))).toBeNull();
  });

  it("never carries a source to another account or an empty id", () => {
    setRecoverySource("a".repeat(64), "friend");
    expect(peekRecoverySource("b".repeat(64))).toBeNull();
    setRecoverySource("", "device");
    expect(peekRecoverySource("")).toBeNull();
  });

  it("carries Start empty like any other source", () => {
    setRecoverySource("c".repeat(64), "empty");
    expect(peekRecoverySource("c".repeat(64))).toBe("empty");
    expect(takeRecoverySource("c".repeat(64))).toBe("empty");
    expect(takeRecoverySource("c".repeat(64))).toBeNull();
  });
});
