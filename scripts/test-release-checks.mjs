// node --test scripts/test-release-checks.mjs
import assert from "node:assert/strict";
import crypto from "node:crypto";
import test from "node:test";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import {
  checkApkBadging, checkApkSigner, checkManifest, checkProvenance, releaseFiles, signedPackages, verifyUpdaterSignature,
} from "./release-artifact-check.mjs";
import { notesProblems, secretProblems, updaterProblems, versionProblems } from "./release-preflight.mjs";
import { installedProvenance } from "./release-provenance.mjs";
import { missingTests } from "./check-required-tests.mjs";

const base64 = (text) => Buffer.from(text).toString("base64");
const keyId = Buffer.from("0102030405060708", "hex");
function minisign() {
  const { publicKey, privateKey } = crypto.generateKeyPairSync("ed25519");
  const raw = publicKey.export({ format: "der", type: "spki" }).subarray(12);
  const pubkey = base64(`untrusted comment: key\n${Buffer.concat([Buffer.from("Ed"), keyId, raw]).toString("base64")}\n`);
  const sign = (data, name, timestamp) => {
    const signature = crypto.sign(null, crypto.createHash("blake2b512").update(data).digest(), privateKey);
    const trusted = `timestamp:${timestamp}\tfile:${name}`;
    const global = crypto.sign(null, Buffer.concat([signature, Buffer.from(trusted)]), privateKey);
    return base64(["untrusted comment: signature",
      Buffer.concat([Buffer.from("ED"), keyId, signature]).toString("base64"),
      `trusted comment: ${trusted}`, global.toString("base64"), ""].join("\n"));
  };
  return { pubkey, sign };
}

test("an updater signature must match the key, the file, its name and this run", () => {
  const { pubkey, sign } = minisign();
  const data = Buffer.from("installer");
  const check = (changes) => () => verifyUpdaterSignature({
    pubkey, signature: sign(data, "a.exe", 1_000), data, name: "a.exe", since: 900, now: 1_100, ...changes,
  });
  check({})();
  assert.throws(check({ data: Buffer.from("other") }), /does not match the file/);
  assert.throws(check({ pubkey: minisign().pubkey }), /does not match the file/);
  assert.throws(check({ name: "b.exe" }), /names another file/);
  assert.throws(check({ since: 1_001 }), /not from this release run/);
  assert.throws(check({ signature: sign(data, "a.exe", 9_000) }), /not from this release run/);
  const edited = base64(Buffer.from(sign(data, "a.exe", 800), "base64").toString().replace("timestamp:800", "timestamp:1000"));
  assert.throws(check({ signature: edited }), /trusted comment was changed/);
});

test("a signed file name that installed apps would refuse fails the release", () => {
  const { pubkey, sign } = minisign();
  const data = Buffer.from("package");
  const check = (name, version = "0.0.3") => () =>
    verifyUpdaterSignature({ pubkey, signature: sign(data, name, 1_000), data, name, version, since: 900, now: 1_100 });
  for (const version of ["0.0.3", "1.10.0"]) {
    for (const name of Object.values(signedPackages(version))) check(name, version)();
  }
  // The bundler's own rpm name reads as version 0.0.3-1.x86 to every app since 0.0.2.
  assert.throws(check("Yappers-0.0.3-1.x86_64.rpm"), /installed apps read/);
  assert.throws(check("Yappers_0.0.2_amd64.deb"), /installed apps read/);
});

test("the APK must have the release signer, the direct channel and the tag's version", () => {
  const digest = "8f".repeat(32);
  const pinned = digest.toUpperCase().match(/../g).join(":");
  checkApkSigner(`Signer #1 certificate SHA-256 digest: ${digest}\n`, pinned);
  assert.throws(() => checkApkSigner(`Signer #1 certificate SHA-256 digest: ${"00".repeat(32)}\n`, pinned));
  assert.throws(() => checkApkSigner("", pinned));
  const badging = (changes = {}) => {
    const { name = "io.yappers.app", code = 3, permission = "REQUEST_INSTALL_PACKAGES", extra = "" } = changes;
    return `package: name='${name}' versionCode='${code}' versionName='0.0.3' platformBuildVersionName='16'\n`
      + `uses-permission: name='android.permission.${permission}'\n${extra}native-code: 'arm64-v8a'\n`;
  };
  const check = (text, abi = "arm64-v8a") => () => checkApkBadging(text, { version: "0.0.3", abi });
  check(badging())();
  assert.throws(check(badging({ name: "io.other" })), /package name or version/);
  assert.throws(check(badging({ code: 2 })), /package name or version/);
  assert.throws(check(badging({ permission: "INTERNET" })), /direct-channel/);
  assert.throws(check(badging({ extra: "application-debuggable\n" })), /debuggable/);
  assert.throws(check(badging(), "x86_64"), /x86_64 alone/);
});

test("latest.json must name this release's files and signatures", () => {
  const signatures = Object.fromEntries(Object.values(signedPackages("0.0.3")).map((name) => [name, base64(name)]));
  const url = (name) => `https://github.com/o/r/releases/download/v0.0.3/${name}`;
  const manifest = () => ({
    version: "0.0.3", notes: "n", pub_date: "2026-12-19T00:00:00Z",
    platforms: Object.fromEntries(Object.entries(signedPackages("0.0.3"))
      .map(([platform, name]) => [platform, { url: url(name), signature: signatures[name] }])),
    android: { version: "0.0.3", notes: "n", url: url("Yappers_0.0.3_android_arm64.apk"), sha256: "ab" },
  });
  const check = (change) => () => {
    const value = manifest();
    change(value);
    checkManifest(value, { version: "0.0.3", repository: "o/r", signatures, apkSha256: "ab" });
  };
  check(() => {})();
  assert.throws(check((value) => { value.version = "0.0.2"; }));
  assert.throws(check((value) => { value.platforms["linux-x86_64"].signature = "x"; }));
  assert.throws(check((value) => { delete value.platforms["linux-x86_64-rpm"]; }));
  assert.throws(check((value) => { value.android.sha256 = "cd"; }));
  assert.throws(check((value) => { delete value.android; }));
  // apps/desktop/src/features/updates/updateModel.ts refuses longer Android notes.
  check((value) => { value.android.notes = "n".repeat(32_768); })();
  assert.throws(check((value) => { value.android.notes = "n".repeat(32_769); }), /notes/);
});

test("release notes that Android would refuse are refused before the builds", () => {
  assert.deepEqual(notesProblems("Fixes"), []);
  // The workflow ends them with a newline.
  assert.deepEqual(notesProblems("n".repeat(32_767)), []);
  assert.match(notesProblems("n".repeat(32_768))[0], /32768/);
  assert.match(notesProblems("  \n")[0], /empty/);
});

test("the published provenance describes the executable the installer holds", () => {
  const built = Buffer.from("MZ..__TAURI_BUNDLE_TYPE_VAR_UNK..end");
  const installed = Buffer.from("MZ..__TAURI_BUNDLE_TYPE_VAR_NSS..end");
  const sha256 = (bytes) => crypto.createHash("sha256").update(bytes).digest("hex");
  const sidecar = { schemaVersion: 1, sourceSha: "a".repeat(40), profile: "release", binarySha256: sha256(built), clean: true };
  const published = installedProvenance(sidecar, installed);
  assert.deepEqual(published, { ...sidecar, binarySha256: sha256(installed) });
  checkProvenance(published, installed, sidecar.sourceSha);
  // The build's own sidecar names the bytes before the bundler marks them.
  assert.throws(() => checkProvenance(sidecar, installed, sidecar.sourceSha), /another executable/);
  assert.throws(() => checkProvenance({ ...published, clean: false }, installed, sidecar.sourceSha), /clean/);
  assert.throws(() => checkProvenance(published, installed, "b".repeat(40)), /another commit/);
  assert.throws(() => installedProvenance(sidecar, Buffer.from("MZ..__TAURI_BUNDLE_TYPE_VAR_NSS..other")), /not the one/);
  assert.throws(() => installedProvenance(sidecar, built), /not the one/);
});

test("every APK of a release is the one its installs update to", () => {
  // latest.json has one Android entry and the app no architecture choice.
  assert.deepEqual(releaseFiles("0.0.3").filter((name) => name.endsWith(".apk")), ["Yappers_0.0.3_android_arm64.apk"]);
});

test("the release list holds every file of the last local release", () => {
  const files = releaseFiles("0.0.2");
  assert.equal(new Set(files).size, files.length);
  for (const name of ["latest.json", "SHA256SUMS.txt", "Yappers_0.0.2_x86_64.rpm", "Yappers.app.tar.gz",
    "Yappers.app.tar.gz.sig", "Yappers_0.0.2_aarch64.dmg", "Yappers_0.0.2_amd64.AppImage",
    "Yappers_0.0.2_amd64.AppImage.sig", "Yappers_0.0.2_amd64.deb", "Yappers_0.0.2_android_arm64.apk",
    "Yappers_0.0.2_x64-setup.exe", "Yappers_0.0.2_x64-setup.exe.sig"]) {
    assert.ok(files.includes(name), name);
  }
});

test("preflight refuses a wrong tag, a missing secret and a bad updater configuration", () => {
  assert.match(versionProblems("0.0.3")[0], /must look like/);
  assert.ok(versionProblems("v99.0.0").length >= 7, "every version source is compared");
  const all = new Proxy({}, { get: () => true });
  assert.deepEqual(secretProblems(all), []);
  assert.equal(secretProblems({}).length, 12);
  const without = (...names) => secretProblems(new Proxy({}, { get: (_, name) => !names.includes(name) }));
  assert.deepEqual(without("APPLE_ID"), []);
  assert.deepEqual(without("APPLE_API_ISSUER"), []);
  assert.match(without("APPLE_ID", "APPLE_API_ISSUER")[0], /notarization/);
  assert.deepEqual(without("RELEASES_TOKEN"), ["secret RELEASES_TOKEN is not set"]);
  const updater = { pubkey: "k", endpoints: ["https://github.com/o/r/releases/latest/download/latest.json"] };
  assert.deepEqual(updaterProblems(updater), []);
  assert.equal(updaterProblems({ pubkey: "", endpoints: ["http://x/latest.json"], dangerousInsecureTransportProtocol: true }).length, 3);
});

test("a required test must have run and passed", () => {
  const log = "test vault::tests::a ... ok\r\n\u001b[32mtest state::b::c ... FAILED\u001b[0m\n"
    + "test state::d ... ignored, why\ntest bots::stop_one ... ok\ntest bots::stop_two ... ignored\n";
  assert.deepEqual(missingTests(log, "# comment\n\nvault::tests::a\ntests::a\n"), []);
  assert.deepEqual(missingTests(log, "state::b::c\nstate::d\nstate::e\n"), [
    "state::b::c (FAILED)", "state::d (ignored)", "state::e (did not run)",
  ]);
  // A shared prefix must not let one passing test stand in for its siblings.
  assert.deepEqual(missingTests(log, "bots::stop_\nbots::\nstop_two\n"), [
    "bots::stop_ (did not run)", "bots:: (did not run)", "stop_two (ignored)",
  ]);
});

test("every required Windows test is a test in the source and not ignored", () => {
  const names = readFileSync(new URL("./windows-required-tests.txt", import.meta.url), "utf8")
    .split(/\r?\n/).filter((line) => line && !line.startsWith("#")).map((line) => line.split("::").at(-1));
  assert.ok(names.length > 0 && names.every(Boolean), "each line names one test");
  const source = execFileSync("git", ["grep", "-h", "-B8", "-E", `fn (${names.join("|")})\\(`, "--", "*.rs"],
    { cwd: new URL("..", import.meta.url), encoding: "utf8", maxBuffer: 2 ** 26 });
  for (const name of names) {
    const at = source.search(new RegExp(`fn ${name}\\(`));
    assert.ok(at >= 0, `${name} is not in the source`);
    const before = source.slice(0, at).split("\n").slice(-9, -1);
    const attributes = before.slice(before.findLastIndex((line) => /^\s*\}?\s*$/.test(line)) + 1).join("\n");
    assert.match(attributes, /#\[(tokio::)?test/, `${name} is not a test`);
    assert.doesNotMatch(attributes, /#\[ignore/, `${name} is ignored`);
  }
});

test("every job that reads a release secret runs in the release environment, and no other does", () => {
  // Anyone with write access can read a repository secret through a workflow of their own.
  const workflow = (name) => readFileSync(new URL(`../.github/workflows/${name}`, import.meta.url), "utf8").replace(/\r/g, "");
  // Not the file name set-release-secrets.ps1.
  const reads = (text) => /(?<![\w-])secrets\s*(\.(?!GITHUB_TOKEN\b)|\[)|^\s*secrets:|toJSON\(secrets\)/m.test(text);
  const jobs = workflow("release.yml").split(/^jobs:$/m)[1].split(/^ {2}(?=[\w-]+:$)/m).slice(1);
  const names = (wanted) => jobs.filter(wanted).map((job) => job.slice(0, job.indexOf(":"))).sort();
  assert.deepEqual(names(reads), ["android", "linux", "macos", "preflight", "release", "windows"]);
  assert.deepEqual(names((job) => /^ {4}environment: release$/m.test(job)), names(reads));
  assert.equal(reads(workflow("release.yml").split(/^jobs:$/m)[0]), false);
  for (const name of ["ci.yml", "docker-images.yml"]) assert.equal(reads(workflow(name)), false, name);
});
