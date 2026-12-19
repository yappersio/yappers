// node --test scripts/test-release-checks.mjs
import assert from "node:assert/strict";
import crypto from "node:crypto";
import test from "node:test";
import {
  checkApkBadging, checkApkSigner, checkManifest, releaseFiles, signedPackages, verifyUpdaterSignature,
} from "./release-artifact-check.mjs";
import { secretProblems, updaterProblems, versionProblems } from "./release-preflight.mjs";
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
});

test("the release list holds every file of the last local release", () => {
  const files = releaseFiles("0.0.2");
  assert.equal(new Set(files).size, files.length);
  for (const name of ["latest.json", "SHA256SUMS.txt", "Yappers-0.0.2-1.x86_64.rpm", "Yappers.app.tar.gz",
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
  const log = "test vault::tests::a ... ok\r\n\u001b[32mtest state::b::c ... FAILED\u001b[0m\ntest state::d ... ignored, why\n";
  assert.deepEqual(missingTests(log, "# comment\n\nvault::tests::\n"), []);
  assert.deepEqual(missingTests(log, "state::b::\nstate::d\nstate::e\n"), [
    "state::b:: (failed: state::b::c)", "state::d (no matching test ran)", "state::e (no matching test ran)",
  ]);
});
