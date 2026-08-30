import assert from "node:assert/strict";
import { mkdtemp, readFile, readdir, rm } from "node:fs/promises";
import os from "node:os";
import path from "node:path";

import { assertFlow0Evidence, writeFlow0Evidence } from "./flow-0-evidence.mjs";

const root = await mkdtemp(path.join(os.tmpdir(), "hub-flow0-evidence-test-"));
const file = path.join(root, "evidence.json");

try {
  const success = fixture();
  assert.doesNotThrow(() => assertFlow0Evidence(success));
  const failure = fixture();
  failure.complete = false;
  failure.execution.teardownStatus = "failed";
  failure.execution.processLeak = true;
  failure.execution.redactionResult = "failed";
  failure.failure = { phase: "teardown", code: "process_leak" };
  assert.doesNotThrow(() => assertFlow0Evidence(failure));

  const retry = fixture();
  retry.execution.manualRetryCount = 1;
  assert.throws(() => assertFlow0Evidence(retry));
  const extra = fixture();
  extra.rawPath = "forbidden";
  assert.throws(() => assertFlow0Evidence(extra));
  const invalidDisposition = fixture();
  invalidDisposition.backupCorrelation.disposition = "invented_success";
  assert.throws(() => assertFlow0Evidence(invalidDisposition));
  const rawIdentity = fixture();
  rawIdentity.backupCorrelation.accountId = "raw-account";
  assert.throws(() => assertFlow0Evidence(rawIdentity));

  await assert.rejects(
    writeFlow0Evidence(file, fixture(), ["embedded_recipient_offline_deferred"]),
    /secret bytes/u,
  );
  assert.deepEqual(await readdir(root), []);

  await writeFlow0Evidence(file, fixture(), ["absent-secret"]);
  const written = JSON.parse(await readFile(file, "utf8"));
  assert.deepEqual(written, fixture());
  assert.deepEqual(await readdir(root), ["evidence.json"]);
} finally {
  await rm(root, { recursive: true, force: true });
}

process.stdout.write("Flow 0 evidence tests passed.\n");

function fixture() {
  return {
    complete: true,
    execution: {
      executionHead: "1".repeat(40),
      runtimeSourceSha: "2".repeat(40),
      binarySha256: "3".repeat(64),
      harnessSha256: "4".repeat(64),
      sharedHarnessSha256: "5".repeat(64),
      isolatedClients: true,
      manualRetryCount: 0,
      productRetryActions: 1,
      teardownStatus: "complete",
      processLeak: false,
      redactionResult: "green",
    },
    phases: [{ name: "account_backup_resume", status: "passed" }],
    backupCorrelation: {
      action: "confirm_submitted",
      visibleStage: "home",
      visibleError: "none",
      buttonState: "absent",
      accountState: "ready",
      backupPending: false,
      disposition: "home_visible",
    },
    accountDevice: { pairedRestartExact: true },
    friendship: { acceptedOnA1A2B: true },
    messages: {
      onlinePaired: {
        deliveryToken: "a".repeat(16),
        packetToken: "b".repeat(16),
        exactlyOneArchiveEffect: true,
        initialSendAttemptObserved: true,
      },
      mailboxTruth: "embedded_recipient_offline_deferred",
    },
    relationshipControls: { ignoredPending: true, blockedIgnored: true },
    failure: null,
  };
}
