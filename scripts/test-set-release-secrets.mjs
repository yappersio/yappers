// node --test scripts/test-set-release-secrets.mjs   (Windows PowerShell only)
// Runs set-release-secrets.ps1 against a stand-in `gh` and made-up values.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const script = fileURLToPath(new URL("./set-release-secrets.ps1", import.meta.url));
const skip = process.platform !== "win32";
const SENTINEL = "synthetic-secret-value";

/**
 * The environment whose first `gh` is the stand-in in `bin`. The real one must be out of reach: it
 * would set secrets of the real repository. Windows takes one of two keys that differ in case, so
 * PATH is replaced under its only key, `gh` is resolved before anything runs, and a `gh` that was
 * reached anyway has no login.
 */
function standInEnvironment(root, bin) {
  const env = Object.fromEntries(Object.entries(process.env).filter(([name]) => !/^(path|gh_.*|github_.*)$/i.test(name)));
  env.PATH = [bin, path.join(process.env.SystemRoot, "System32"),
    path.join(process.env.SystemRoot, "System32", "WindowsPowerShell", "v1.0")].join(";");
  env.GH_CONFIG_DIR = path.join(root, "no-login");
  env.GH_TOKEN = "not-a-token";
  const found = spawnSync("powershell.exe", ["-NoProfile", "-Command",
    "Get-Command gh -CommandType Application | ForEach-Object { $_.Source }"], { encoding: "utf8", windowsHide: true, env });
  assert.equal(found.stdout.trim().toLowerCase(), path.join(bin, "gh.cmd").toLowerCase(), "only the stand-in gh may be found");
  return env;
}

/** Runs the script over `files` with a `gh` that logs its stdin and ends with `exit`. */
function run(files, { exit = 0, args } = {}) {
  const root = mkdtempSync(path.join(os.tmpdir(), "release-secrets-"));
  try {
    const bin = path.join(root, "bin"), folder = path.join(root, "folder"), log = path.join(root, "sent.txt");
    mkdirSync(bin);
    mkdirSync(folder);
    writeFileSync(log, "");
    // Like a wrapper that repeats what it was given on both streams.
    writeFileSync(path.join(bin, "gh.mjs"), `import fs from "node:fs";
      const input = fs.readFileSync(0);
      fs.appendFileSync(${JSON.stringify(log)}, process.argv.slice(2).join(" ") + " | " + input.toString("base64") + "\\n");
      console.log("out " + input); console.error("err " + input); process.exitCode = ${exit};`);
    writeFileSync(path.join(bin, "gh.cmd"), `@"${process.execPath}" "%~dp0gh.mjs" %*\r\n`);
    for (const [name, content] of Object.entries(files)) writeFileSync(path.join(folder, name), content);
    const env = standInEnvironment(root, bin);
    const result = spawnSync("powershell.exe",
      ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", script, ...(args ?? ["-From", folder])],
      { encoding: "utf8", windowsHide: true, env });
    return { status: result.status, output: result.stdout + result.stderr, sent: readFileSync(log, "utf8") };
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

const p8 = "-----BEGIN PRIVATE KEY-----\nMADEUPMADEUPMADEUPMADEUPMADEUPMADEUPMADEUP\n-----END PRIVATE KEY-----\n";

test("a value reaches gh over stdin exactly, and only names are printed", { skip }, () => {
  const { status, output, sent } = run({ "RELEASES_TOKEN.txt": `\ufeff  ${SENTINEL} \r\n`, "APPLE_ID.txt": "REPLACE_ME with it\n" });
  assert.equal(status, 0, output);
  assert.equal(sent, `secret set RELEASES_TOKEN -R executionreverted/the-web | ${Buffer.from(SENTINEL).toString("base64")}\n`);
  assert.match(output, /set {6}RELEASES_TOKEN/);
  assert.match(output, /skipped {2}APPLE_ID/);
  assert.doesNotMatch(output, new RegExp(SENTINEL));
});

test("a failing gh cannot put the value on the screen", { skip }, () => {
  const { status, output } = run({ "RELEASES_TOKEN.txt": SENTINEL }, { exit: 4 });
  assert.equal(status, 1);
  assert.match(output, /RELEASES_TOKEN.*exit code 4/);
  assert.doesNotMatch(output, new RegExp(SENTINEL));
  const check = run({}, { exit: 4, args: ["-Check"] });
  assert.equal(check.status, 1);
  assert.match(check.output, /exit code 4/);
});

test("a refused file names the secret, never the file", { skip }, () => {
  for (const files of [
    { "AuthKey_ABCDE12345.p8": p8, "AuthKey_FGHIJ67890.p8": p8 }, // Apple puts the key ID in the name
    { [`${SENTINEL}.p12`]: "not a certificate".repeat(9) },
    { "APPLE_API_KEY_ID.txt": `${SENTINEL}\nsecond line` },
    { "RELEASES_TOKEN.txt": " \n" },
    { "updater.key": SENTINEL },
  ]) {
    const { status, output, sent } = run(files);
    assert.equal(status, 1, output);
    assert.equal(sent, "", "nothing is sent when one file is refused");
    assert.match(output, /^(APPLE|TAURI|RELEASES)_[A-Z0-9_]+: /m);
    assert.doesNotMatch(output, /AuthKey|ABCDE12345|FGHIJ67890|updater\.key|\.p12/);
    assert.doesNotMatch(output, new RegExp(SENTINEL));
  }
});
