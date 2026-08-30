import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { mkdir, rename, unlink, writeFile } from "node:fs/promises";
import path from "node:path";

const MAX_EVIDENCE_BYTES = 1_048_576;

export async function writeFlow0Evidence(file, value, secretValues) {
  assertFlow0Evidence(value);
  assert.ok(secretValues.length > 0, "Flow 0 evidence secret registry is empty");
  const bytes = Buffer.from(`${JSON.stringify(value, null, 2)}\n`, "utf8");
  assert.ok(bytes.length <= MAX_EVIDENCE_BYTES, "Flow 0 evidence exceeds 1 MiB");
  for (const secret of secretValues) {
    assert.equal(typeof secret, "string");
    assert.ok(secret.length > 0);
    assert.equal(
      bytes.includes(Buffer.from(secret, "utf8")),
      false,
      "Flow 0 evidence contains secret bytes",
    );
  }
  await mkdir(path.dirname(file), { recursive: true });
  const temporary = `${file}.tmp-${process.pid}-${randomUUID()}`;
  try {
    await writeFile(temporary, bytes, { flag: "wx" });
    await rename(temporary, file);
  } finally {
    await unlink(temporary).catch((error) => {
      if (error?.code !== "ENOENT") throw error;
    });
  }
}

export function assertFlow0Evidence(value) {
  assertExactKeys(value, [
    "complete",
    "execution",
    "phases",
    "accountDevice",
    "friendship",
    "messages",
    "relationshipControls",
    "failure",
  ]);
  assert.equal(typeof value.complete, "boolean");
  assertExactKeys(value.execution, [
    "executionHead",
    "runtimeSourceSha",
    "binarySha256",
    "harnessSha256",
    "sharedHarnessSha256",
    "isolatedClients",
    "manualRetryCount",
    "productRetryActions",
    "teardownStatus",
    "processLeak",
    "redactionResult",
  ]);
  assert.match(value.execution.executionHead, /^[0-9a-f]{40}$/u);
  assert.match(value.execution.runtimeSourceSha, /^[0-9a-f]{40}$/u);
  for (const key of ["binarySha256", "harnessSha256", "sharedHarnessSha256"]) {
    assert.match(value.execution[key], /^[0-9a-f]{64}$/u);
  }
  assert.equal(value.execution.isolatedClients, true);
  assert.equal(value.execution.manualRetryCount, 0);
  assert.ok(Number.isSafeInteger(value.execution.productRetryActions));
  assert.ok(value.execution.productRetryActions >= 0 && value.execution.productRetryActions <= 1);
  assert.match(value.execution.teardownStatus, /^(complete|failed)$/u);
  assert.equal(typeof value.execution.processLeak, "boolean");
  assert.match(value.execution.redactionResult, /^(pending|green|failed)$/u);
  assert.ok(Array.isArray(value.phases) && value.phases.length <= 16);
  for (const item of value.phases) {
    assertExactKeys(item, ["name", "status"]);
    assert.match(item.name, /^[a-z0-9_]{1,64}$/u);
    assert.equal(item.status, "passed");
  }
  if (value.failure !== null) {
    assertExactKeys(value.failure, ["phase", "code"]);
    assert.match(value.failure.phase, /^[a-z0-9_]{1,64}$/u);
    assert.match(value.failure.code, /^[a-z0-9_]{1,64}$/u);
  }
  validateBoundedJson(value.accountDevice, "accountDevice");
  validateBoundedJson(value.friendship, "friendship");
  validateBoundedJson(value.messages, "messages");
  validateBoundedJson(value.relationshipControls, "relationshipControls");
}

function validateBoundedJson(value, location) {
  if (value === null) return;
  assert.ok(typeof value === "object" && !Array.isArray(value), `${location} must be an object`);
  for (const [key, item] of Object.entries(value)) {
    assert.match(key, /^[a-z][A-Za-z0-9]{0,63}$/u, `${location}.${key} key invalid`);
    if (typeof item === "boolean") continue;
    if (typeof item === "number") {
      assert.ok(Number.isSafeInteger(item) && item >= 0 && item <= 1_000_000);
      continue;
    }
    if (typeof item === "string") {
      assert.ok(Buffer.byteLength(item, "utf8") <= 64);
      assert.match(item, /^[a-z0-9_]{1,64}$/u);
      continue;
    }
    validateBoundedJson(item, `${location}.${key}`);
  }
}

function assertExactKeys(value, keys) {
  assert.ok(value !== null && typeof value === "object" && !Array.isArray(value));
  assert.deepEqual(Object.keys(value), keys);
}
