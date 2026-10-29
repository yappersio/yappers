import assert from "node:assert/strict";
import { createReadStream } from "node:fs";
import path from "node:path";
import { hashFileSha256 } from "./binary-provenance.mjs";

export const RUNTIME_E2E_MARKER = "YAPPERS_RUNTIME_E2E_NOTICE_SINK_V1";
/** The off-screen, never-focused client switch; only builds that read it carry the name. */
export const RUNTIME_BACKGROUND_ENV = "HUB_E2E_BACKGROUND";
/** Off-screen windows keep rendering only without WebView2's background and occlusion throttles. */
export const BACKGROUND_BROWSER_ARGUMENTS = [
  "--disable-background-timer-throttling",
  "--disable-renderer-backgrounding",
  "--disable-backgrounding-occluded-windows",
  "--disable-features=CalculateNativeWinOcclusion",
];

/** Refuse product binaries before launch: their WebView overrides are hardened. */
export async function assertRuntimeE2eExecutable(executable, platform = process.platform) {
  if (platform === "win32") await assertRuntimeMarker(executable);
}
export async function assertRuntimeE2ePayload(installed, source, platform = process.platform) {
  await assertRuntimeE2eExecutable(installed, platform);
  await assertRuntimeE2eExecutable(source, platform);
  assert.equal(
    await hashFileSha256(installed), await hashFileSha256(source),
    "Installed payload is not the runtime-e2e build",
  );
}
async function assertRuntimeMarker(executable, name = RUNTIME_E2E_MARKER) {
  const marker = Buffer.from(name);
  let tail = Buffer.alloc(0);
  for await (const chunk of createReadStream(executable)) {
    const bytes = Buffer.concat([tail, chunk]);
    if (bytes.includes(marker)) return;
    tail = bytes.subarray(Math.max(0, bytes.length - marker.length + 1));
  }
  assert.fail(
    "Runtime harness requires an unsigned --features runtime-e2e binary; rebuild it first",
  );
}
/** An older runtime-e2e build ignores the switch and would show its windows on screen. */
export async function assertBackgroundSupported(executable) {
  await assertRuntimeMarker(executable, RUNTIME_BACKGROUND_ENV);
}

export async function assertNoticeSinkSupported(executable, env) {
  if (env.HUB_E2E_NOTIFICATION_LOG !== undefined) await assertRuntimeMarker(executable);
}

export function runtimeBuildArgs(platform = process.platform) {
  return [
    "build",
    "--offline",
    "--release",
    "-p",
    "hub-desktop",
    "--features",
    platform === "linux" ? "runtime-e2e,webdriver" : "runtime-e2e",
    "--bin",
    "hub-desktop",
  ];
}
export function runtimeTargetDirectory(repository, env = process.env) {
  const directory = path.resolve(
    env.CARGO_TARGET_DIR ?? path.join(repository, "target/runtime-e2e"),
  );
  assert.notEqual(
    directory.toLowerCase(),
    path.resolve(repository, "target").toLowerCase(),
    "runtime-e2e requires an isolated target directory",
  );
  return directory;
}
export function runtimeExecutable(repository, env = process.env) {
  return path.join(
    runtimeTargetDirectory(repository, env),
    "release",
    process.platform === "win32" ? "yappers.exe" : "yappers",
  );
}
