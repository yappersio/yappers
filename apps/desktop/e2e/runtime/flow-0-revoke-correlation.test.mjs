import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

const module = await import("./flow-0-revoke-correlation.mjs").catch(() => ({}));
const { classifyFlow0RevokedAttempt } = module;

assert.equal(
  typeof classifyFlow0RevokedAttempt,
  "function",
  "revoked-attempt classifier is required",
);

assert.equal(
  classifyFlow0RevokedAttempt(input({ localRejected: true })),
  "local_rejected",
);
assert.equal(
  classifyFlow0RevokedAttempt(input({ currentSenderAuthorityCount: 1 })),
  "remote_sender_authority",
);
assert.equal(
  classifyFlow0RevokedAttempt(input({ currentSenderAuthorityCount: 2 })),
  "remote_sender_authority",
);
assert.equal(classifyFlow0RevokedAttempt(input()), null, "pending spinner is not rejection");
assert.equal(
  classifyFlow0RevokedAttempt(input({ barrierDelivered: true })),
  null,
  "later active barrier alone cannot prove revoked rejection",
);

for (const overrides of [
  { recipientBodyCount: 1 },
  { recipientPacketCount: 1 },
  { verifiedReceipt: true },
  { baselineSenderAuthorityCount: 8, currentSenderAuthorityCount: 8 },
]) {
  assert.throws(() => classifyFlow0RevokedAttempt(input(overrides)));
}

{
  const smoke = await readFile(
    new URL("../flow-0-product-dom-smoke.mjs", import.meta.url),
    "utf8",
  );
  assert.doesNotMatch(smoke, /waitForLocalRevoke/u);
  assert.doesNotMatch(smoke, /message-composer-error/u);
  assert.doesNotMatch(smoke, /setTimeout|sleep\(/u);
}

process.stdout.write("Flow 0 revoked-attempt correlation tests passed.\n");

function input(overrides = {}) {
  return {
    barrierDelivered: true,
    localRejected: false,
    baselineSenderAuthorityCount: 0,
    currentSenderAuthorityCount: 0,
    recipientBodyCount: 0,
    recipientPacketCount: 0,
    verifiedReceipt: false,
    ...overrides,
  };
}
