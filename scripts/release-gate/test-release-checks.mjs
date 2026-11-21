import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { PLATFORM_CHECKS, sha256Bytes } from "./gate-evidence.mjs";

const script = path.join("scripts", "release-version-check.ps1");
const overrides = path.join(
  "target",
  "updater-evidence",
  "release-gate",
  "overrides",
);

function run(...args) {
  const result = spawnSync(
    "powershell.exe",
    ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", script, ...args],
    { encoding: "utf8", windowsHide: true, timeout: 120_000 },
  );
  return `${result.stdout}\n${result.stderr}`;
}

test("the release checker requires the Windows updater gate by default", { skip: process.platform !== "win32" }, () => {
  assert.match(run(), /updater gate evidence requires -UpdaterGateFrom/u);
});

test("every version source of this tree names the same release", { skip: process.platform !== "win32" }, () => {
  const output = run();
  assert.match(output, /apps\/desktop\/src-tauri\/tauri\.conf\.json: \d+\.\d+\.\d+/u);
  assert.doesNotMatch(output, /version mismatch/u);
  assert.doesNotMatch(output, /no app version|is not a valid SemVer|cannot be encoded|is outside 1..|does not (read|assign)/u);
});

test("skipping the gate needs a logged owner override",{ skip: process.platform !== "win32" }, () => {
  assert.match(run("-SkipUpdaterGate"), /requires an owner override reason/u);
  const reason = `gate-test ${process.pid} ${Date.now()}`;
  const output = run("-SkipUpdaterGate", "-OwnerOverride", reason);
  assert.match(output, /OWNER OVERRIDE/u);
  const written = readdirSync(overrides).filter((name) => name.endsWith(".json"));
  try {
    const log = written.find((name) => {
      const text = readFileSync(path.join(overrides, name), "utf8");
      return text.includes(reason);
    });
    assert.ok(log, "the owner override was not logged");
  } finally {
    for (const name of written) {
      if (name.startsWith("override-")) {
        rmSync(path.join(overrides, name), { force: true });
      }
    }
  }
});

function write(relative, text, root) {
  const file = path.join(root, relative);
  mkdirSync(path.dirname(file), { recursive: true });
  writeFileSync(file, text);
}

function evidenceRepository() {
  const root = mkdtempSync(path.join(os.tmpdir(), "release-check-"));
  write(
    "apps/desktop/package.json",
    JSON.stringify({ name: "gate", version: "0.1.1" }),
    root,
  );
  write(
    "apps/desktop/src-tauri/tauri.conf.json",
    JSON.stringify({ version: "0.1.1", bundle: { iOS: { bundleVersion: "5" } } }),
    root,
  );
  write(
    "apps/desktop/src-tauri/Cargo.toml",
    '[package]\nname = "hub-desktop"\nversion = "0.1.1"\n',
    root,
  );
  write(
    "Cargo.lock",
    '[[package]]\nname = "hub-desktop"\nversion = "0.1.1"\n',
    root,
  );
  write(
    "apps/desktop/src-tauri/gen/apple/project.yml",
    "CFBundleShortVersionString: 0.1.1\nCFBundleVersion: 5\n",
    root,
  );
  write(
    "apps/desktop/src-tauri/gen/apple/hub-desktop_iOS/Info.plist",
    [
      "<plist><dict>",
      "<key>CFBundleShortVersionString</key><string>0.1.1</string>",
      "<key>CFBundleVersion</key><string>5</string>",
      "</dict></plist>",
    ].join("\n"),
    root,
  );
  write(
    "apps/desktop/src-tauri/gen/android/app/build.gradle.kts",
    [
      'val appVersion = appConfig["version"]',
      "val versionCode = appVersionCode.toInt()",
      "val versionName = appVersion",
      "val code = versionParts[0] * 1000000 + versionParts[1] * 1000 + versionParts[2]",
    ].join("\n"),
    root,
  );
  write(
    "apps/desktop/scripts/android-play-version.mjs",
    "const code = major * 1_000_000 + minor * 1_000 + patch;\n",
    root,
  );

  const evidence = path.join(
    root,
    "target/updater-evidence",
  );
  const files = {
    fromInstallerSha256: path.join(evidence, "Yappers Updater Test_0.1.0_x64-setup.exe"),
    fromPayloadSha256: path.join(evidence, "expected-0.1.0.exe"),
    toInstallerSha256: path.join(
      evidence,
      "server/Yappers Updater Test_0.1.1_x64-setup.exe",
    ),
    toPayloadSha256: path.join(evidence, "expected-0.1.1.exe"),
  };
  const binaries = {};
  for (const [key, file] of Object.entries(files)) {
    mkdirSync(path.dirname(file), { recursive: true });
    const bytes = Buffer.from(key);
    writeFileSync(file, bytes);
    binaries[key] = sha256Bytes(bytes);
  }

  const git = (...args) =>
    execFileSync("git", ["-C", root, ...args], { encoding: "utf8" }).trim();
  git("init", "--quiet");
  git("config", "user.email", "gate@example.invalid");
  git("config", "user.name", "Gate");
  git("add", ".");
  git("commit", "--quiet", "-m", "release");
  git("tag", "v0.1.0");
  const head = git("rev-parse", "HEAD");

  const file = path.join(
    evidence,
    "release-gate/updater-gate-0.1.0-to-0.1.1.json",
  );
  mkdirSync(path.dirname(file), { recursive: true });
  writeFileSync(
    file,
    JSON.stringify(
      {
        schemaVersion: 1,
        platform: "windows",
        gate: "updater",
        fromVersion: "0.1.0",
        toVersion: "0.1.1",
        fromTag: "v0.1.0",
        fromTagSha: head,
        sourceSha: head,
        worktreeState: "clean",
        binaries,
        startedAt: "2026-11-18T00:00:00.000Z",
        finishedAt: "2026-11-18T00:10:00.000Z",
        passed: true,
        checks: PLATFORM_CHECKS.windows.map((id) => ({
          id,
          passed: true,
          detail: "ok",
        })),
      },
      null,
      2,
    ),
  );
  return { root, file };
}

test("the release checker accepts bound evidence and refuses a skipped check", { skip: process.platform !== "win32" }, () => {
  const { root, file } = evidenceRepository();
  try {
    const good = spawnSync(
      "powershell.exe",
      [
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
        script,
        "-RepoRoot",
        root,
        "-UpdaterGateFrom",
        "0.1.0",
      ],
      { encoding: "utf8", windowsHide: true, timeout: 120_000 },
    );
    assert.equal(
      good.status,
      0,
      `${good.stdout}\n${good.stderr}`,
    );
    const value = JSON.parse(readFileSync(file, "utf8"));
    value.checks = value.checks.filter(
      (check) => check.id !== "refusal-tampered-signature",
    );
    writeFileSync(file, JSON.stringify(value, null, 2));
    const bad = spawnSync(
      "powershell.exe",
      [
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
        script,
        "-RepoRoot",
        root,
        "-UpdaterGateFrom",
        "0.1.0",
      ],
      { encoding: "utf8", windowsHide: true, timeout: 120_000 },
    );
    assert.notEqual(bad.status, 0);
    assert.match(`${bad.stdout}\n${bad.stderr}`, /missing check 'refusal-tampered-signature'/u);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
