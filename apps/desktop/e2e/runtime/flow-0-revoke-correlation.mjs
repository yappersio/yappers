import assert from "node:assert/strict";

const MAX_REJECTION_DIAGNOSTICS = 8;

export function classifyFlow0RevokedAttempt(value) {
  assertPlainObject(value);
  assert.deepEqual(Object.keys(value), [
    "barrierDelivered",
    "localRejected",
    "baselineSenderAuthorityCount",
    "currentSenderAuthorityCount",
    "recipientBodyCount",
    "recipientPacketCount",
    "verifiedReceipt",
  ]);
  for (const key of ["barrierDelivered", "localRejected", "verifiedReceipt"]) {
    assert.equal(typeof value[key], "boolean", `${key} must be boolean`);
  }
  for (const key of [
    "baselineSenderAuthorityCount",
    "currentSenderAuthorityCount",
    "recipientBodyCount",
    "recipientPacketCount",
  ]) {
    assert.ok(
      Number.isSafeInteger(value[key]) && value[key] >= 0 && value[key] <= MAX_REJECTION_DIAGNOSTICS,
      `${key} is outside the bounded range`,
    );
  }
  assert.equal(value.recipientBodyCount, 0, "revoked body reached recipient archive");
  assert.equal(value.recipientPacketCount, 0, "revoked packet reached recipient archive");
  assert.equal(value.verifiedReceipt, false, "revoked attempt received a verified receipt");
  if (!value.barrierDelivered) return null;
  if (value.localRejected) return "local_rejected";
  assert.ok(
    value.baselineSenderAuthorityCount < MAX_REJECTION_DIAGNOSTICS,
    "sender-authority diagnostic baseline is saturated",
  );
  assert.ok(
    value.currentSenderAuthorityCount >= value.baselineSenderAuthorityCount,
    "sender-authority diagnostic count regressed",
  );
  const delta = value.currentSenderAuthorityCount - value.baselineSenderAuthorityCount;
  if (delta === 0) return null;
  assert.equal(delta, 1, "sender-authority diagnostic delta is ambiguous");
  return "remote_sender_authority";
}

function assertPlainObject(value) {
  assert.equal(
    value !== null &&
      typeof value === "object" &&
      !Array.isArray(value) &&
      Object.getPrototypeOf(value) === Object.prototype,
    true,
    "revoked-attempt evidence must be a plain object",
  );
}
