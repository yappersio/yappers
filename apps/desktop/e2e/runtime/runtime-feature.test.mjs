import assert from "node:assert/strict";
import { mkdtemp, readFile, writeFile, rm, rmdir } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import {
  assertRuntimeE2eExecutable,
  assertRuntimeE2ePayload,
  assertNoticeSinkSupported,
  assertBackgroundSupported,
  RUNTIME_BACKGROUND_ENV,
  RUNTIME_E2E_MARKER,
  runtimeBuildArgs,
  runtimeTargetDirectory,
} from "./runtime-feature.mjs";

const root = await mkdtemp(path.join(os.tmpdir(), "hub-runtime-feature-test-"));
const binary = path.join(root, "fake-binary");
const installed = path.join(root, "installed");
try {
  assert.equal(runtimeTargetDirectory(root, {}), path.join(root, "target/runtime-e2e"));
  assert.throws(
    () => runtimeTargetDirectory(root, { CARGO_TARGET_DIR: path.join(root, "target") }),
    /isolated/,
  );
  await assertRuntimeE2eExecutable(path.join(root, "absent"), "linux");
  const linux = runtimeBuildArgs("linux"),
    windows = runtimeBuildArgs("win32");
  assert.equal(linux[linux.indexOf("--features") + 1], "runtime-e2e,webdriver");
  assert.notDeepEqual(linux, windows);
  await writeFile(binary, "product binary");
  await assert.rejects(assertRuntimeE2ePayload(binary, binary, "win32"), /requires an unsigned/);
  await assert.rejects(assertRuntimeE2eExecutable(binary, "win32"), /requires an unsigned/);
  await assert.rejects(
    assertNoticeSinkSupported(binary, { HUB_E2E_NOTIFICATION_LOG: "capture" }),
    /requires an unsigned/,
  );
  await assertNoticeSinkSupported(binary, {});
  await assert.rejects(
    assertNoticeSinkSupported(binary, { HUB_E2E_NOTIFICATION_LOG: null }),
    /requires an unsigned/,
  );
  await assert.rejects(
    assertNoticeSinkSupported(binary, { HUB_E2E_NOTIFICATION_LOG: "" }),
    /requires an unsigned/,
  );
  await writeFile(binary, Buffer.concat([Buffer.alloc(65530), Buffer.from(RUNTIME_E2E_MARKER)]));
  await writeFile(installed, "product binary");
  await assert.rejects(assertRuntimeE2ePayload(installed, binary, "win32"), /requires an unsigned/);
  await writeFile(installed, RUNTIME_E2E_MARKER);
  await assert.rejects(assertRuntimeE2ePayload(installed, binary, "win32"), /Installed payload/);
  await writeFile(installed, await readFile(binary));
  await assertRuntimeE2ePayload(installed, binary, "win32");
  await assertRuntimeE2eExecutable(binary, "win32");
  await assertNoticeSinkSupported(binary, { HUB_E2E_NOTIFICATION_LOG: "capture" });
  await assert.rejects(assertBackgroundSupported(binary), /requires an unsigned/);
  await writeFile(binary, `${RUNTIME_E2E_MARKER}${RUNTIME_BACKGROUND_ENV}`);
  await assertBackgroundSupported(binary);
} finally {
  await rm(installed, { force: true });
  await rm(binary, { force: true });
  await rmdir(root);
}
console.log("Runtime feature preflight tests passed (fake binary; no app launched)");
