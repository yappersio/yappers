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

/** An account as GitHub's REST API lists it. */
const account = (login, role_name) => ({ login, role_name, permissions: { push: role_name !== "read", admin: role_name === "admin" } });

/**
 * Runs the script over `files`, or with `-Check` without them. Its `gh` logs every call and its
 * stdin, ends with `exit`, and knows the `secrets` (names) and `accounts` of the repository;
 * `accountsExit` is how listing those accounts ends.
 */
function run(files, { exit = 0, secrets = [], accounts = [], accountsExit = 0 } = {}) {
  const root = mkdtempSync(path.join(os.tmpdir(), "release-secrets-"));
  try {
    const bin = path.join(root, "bin"), folder = path.join(root, "folder"), log = path.join(root, "sent.txt");
    mkdirSync(bin);
    mkdirSync(folder);
    writeFileSync(log, "");
    // Like a wrapper that repeats what it was given on both streams.
    writeFileSync(path.join(bin, "gh.mjs"), `import fs from "node:fs";
      const input = fs.readFileSync(0), call = process.argv.slice(2).join(" ");
      fs.appendFileSync(${JSON.stringify(log)}, call + " | " + input.toString("base64") + "\\n");
      if (call.startsWith("secret list")) console.log(${JSON.stringify(JSON.stringify(secrets.map((name) => ({ name }))))});
      else if (call.startsWith("api ")) { console.log(${JSON.stringify(JSON.stringify(accounts))}); process.exit(${accountsExit}); }
      else console.log("out " + input);
      console.error("err " + input); process.exitCode = ${exit};`);
    writeFileSync(path.join(bin, "gh.cmd"), `@"${process.execPath}" "%~dp0gh.mjs" %*\r\n`);
    for (const [name, content] of Object.entries(files ?? {})) writeFileSync(path.join(folder, name), content);
    const env = standInEnvironment(root, bin);
    const result = spawnSync("powershell.exe",
      ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", script, ...(files ? ["-From", folder] : ["-Check"])],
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
  const check = run(null, { exit: 4 });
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

test("-Check lists names and the accounts with write access, and changes nothing", { skip }, () => {
  const required = ["APPLE_CERTIFICATE", "APPLE_CERTIFICATE_PASSWORD", "APPLE_PROVISIONING_PROFILE", "TAURI_SIGNING_PRIVATE_KEY",
    "TAURI_SIGNING_PRIVATE_KEY_PASSWORD", "ANDROID_KEYSTORE", "ANDROID_KEYSTORE_PASSWORD", "ANDROID_KEY_ALIAS",
    "ANDROID_KEY_PASSWORD", "GOOGLE_SERVICES_JSON", "RELEASES_TOKEN"];
  const secrets = [...required, "APPLE_ID", "APPLE_APP_PASSWORD"];
  const accounts = [account("the-owner", "admin"), account("a-writer", "write"), account("a-reader", "read")];
  const ready = run(null, { secrets, accounts });
  assert.equal(ready.status, 0, ready.output);
  assert.match(ready.output, /present {2}RELEASES_TOKEN/);
  assert.match(ready.output, /^access {3}the-owner \(admin\)\r?$/m);
  assert.match(ready.output, /^access {3}a-writer \(write\)\r?$/m);
  assert.doesNotMatch(ready.output, /a-reader/);
  assert.match(ready.output, /^Ready/m);
  assert.deepEqual(ready.sent.split("\n").filter(Boolean), [
    "secret list -R executionreverted/the-web --json name | ",
    "api repos/executionreverted/the-web/collaborators?per_page=100 | ",
  ]);
  // The accounts are information: they do not decide whether a release can start.
  const unlisted = run(null, { secrets, accountsExit: 1 });
  assert.equal(unlisted.status, 0, unlisted.output);
  assert.match(unlisted.output, /could not list the accounts \(exit code 1\)/);
  const incomplete = run(null, { secrets: required, accounts });
  assert.equal(incomplete.status, 1, incomplete.output);
  assert.match(incomplete.output, /missing {2}APPLE_ID/);
  assert.match(incomplete.output, /^Not ready/m);
});
