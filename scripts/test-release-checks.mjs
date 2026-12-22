// node --test scripts/test-release-checks.mjs
import assert from "node:assert/strict";
import crypto from "node:crypto";
import test from "node:test";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import {
  checkApkBadging, checkApkSigner, checkManifest, checkProvenance, releaseFiles, signedPackages, verifyUpdaterSignature,
} from "./release-artifact-check.mjs";
import { notesProblems, secretProblems, updaterProblems, versionProblems } from "./release-preflight.mjs";
import { installedProvenance } from "./release-provenance.mjs";
import { missingTests } from "./check-required-tests.mjs";
import { parts } from "./windows-full-parts.mjs";
import { chosenOf, chunksOf } from "./windows-test-runner.mjs";
import { onlyWindows, onWindows, testsOf, windowsTests } from "./windows-tests.mjs";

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

test("the Windows tests of a release are found by what the source says, not by a list", () => {
  assert.equal(onlyWindows("windows"), true);
  assert.equal(onlyWindows('all(test, target_os = "windows")'), true);
  assert.equal(onlyWindows('all(windows, feature = "gui")'), true);
  for (const everywhere of ["test", "unix", "not(windows)", 'any(windows, target_os = "macos")', "any(test, windows)", 'feature = "gui"']) {
    assert.equal(onlyWindows(everywhere), false, everywhere);
  }
  assert.equal(onWindows("not(unix)"), true);
  assert.equal(onWindows('all(test, feature = "gui")'), undefined);

  const folder = mkdtempSync(path.join(tmpdir(), "windows-tests-"));
  try {
    const write = (name, text) => {
      mkdirSync(path.dirname(path.join(folder, name)), { recursive: true });
      writeFileSync(path.join(folder, name), text);
    };
    write("src/lib.rs", `mod plain;
mod native;
#[cfg(windows)]
#[path = "elsewhere/registry.rs"]
mod startup;
#[cfg(unix)]
mod posix;
`);
    write("src/plain.rs", `fn everywhere() {}
#[cfg(test)]
mod tests {
    #[test]
    fn ordinary() {
        let text = "a \\" quote and
}
";
        let raw = r#"
}
"#; // a comment }
    }
    #[cfg(windows)]
    #[test]
    fn on_windows() {}
    #[cfg(windows)]
    #[test]
    #[ignore = "slow"]
    fn ignored_on_windows() {}
    #[test]
    #[cfg(not(windows))]
    fn on_unix() {}
}
`);
    write("src/native.rs", `pub fn open() {
    #[cfg(windows)]
    let flags = 1;
}
#[cfg(test)]
mod tests;
`);
    write("src/native/tests.rs", "#[tokio::test(flavor = \"multi_thread\")]\nasync fn beside_windows_code() {}\n");
    write("src/elsewhere/registry.rs", "mod inner {\n    #[test]\n    fn in_a_windows_module() {}\n}\n");
    write("src/posix.rs", "#[test]\nfn never() {}\n");
    write("tests/whole_file.rs", "#![cfg(windows)]\n#[test]\nfn in_a_windows_file() {}\n");
    write("tests/setup.rs", "fn fixture() {\n    #[cfg(windows)]\n    let kind = 1;\n}\n#[test]\nfn with_windows_setup() {}\n");
    const found = testsOf(folder);
    assert.deepEqual(found.filter(({ chosen }) => chosen).map(({ name, certain }) => [name, certain]), [
      ["plain::tests::on_windows", true],
      ["plain::tests::ignored_on_windows", false],
      ["native::tests::beside_windows_code", true],
      ["startup::inner::in_a_windows_module", true],
      ["in_a_windows_file", true],
    ]);
    assert.deepEqual(found.filter(({ chosen }) => !chosen).map(({ name }) => name), ["plain::tests::ordinary", "with_windows_setup"]);
  } finally {
    rmSync(folder, { recursive: true });
  }
});

test("the Windows runner takes exactly the chosen tests, in chunks a command line holds", () => {
  const chosen = new Set(["tests::one", "other::tests::two", "of_another_program"]);
  const listing = "tests::one: test\r\ntests::one_more: test\nother::tests::two: test\na::tests::one: test\ntests::speed: benchmark\n";
  assert.deepEqual(chosenOf(listing, chosen), ["tests::one", "other::tests::two"]);
  assert.deepEqual(chunksOf([]), []);
  assert.deepEqual(chunksOf(["aaa", "bbb", "ccc"], 8), [["aaa", "bbb"], ["ccc"]]);
  // A program with none of them runs nothing: libtest without a name would run every test.
  for (const tests of windowsTests().values()) {
    const names = tests.filter((entry) => entry.chosen).map(({ name }) => name);
    assert.deepEqual(chunksOf(names).flat(), names);
    for (const chunk of chunksOf(names)) assert.ok(chunk.length > 0 && chunk.join(" ").length <= 30_000);
  }
});

test("a release runs every Windows test in one of its parts, and the full suite leaves none out", () => {
  const packages = windowsTests();
  const chosen = [...packages.values()].flat().filter((entry) => entry.chosen);
  assert.ok(chosen.length > 900 && chosen.length < 3_000, `${chosen.length} chosen tests`);
  for (const file of ["tests/sibling_mailbox_carrier.rs", "tests/sibling_sync_latency.rs"]) {
    const left = packages.get("hub-app").filter((entry) => entry.file === file);
    assert.ok(left.length > 0 && left.every((entry) => !entry.chosen), file);
  }
  // The one test that must not lose its proof: a real key store, two devices.
  assert.ok(chosen.some(({ name }) => name.endsWith("a_long_history_is_checkpointed_at_pairing_and_the_joiner_installs_it")));

  const ci = readFileSync(new URL("../.github/workflows/ci.yml", import.meta.url), "utf8");
  const [app, rest] = [...ci.matchAll(/^ {12}packages: (.*)\n {12}tests: (.*)$/gm)].map(([, cargo, tests]) => ({ cargo, tests }));
  assert.equal(app.cargo, app.tests.split(" ").map((name) => `-p ${name}`).join(" "));
  assert.equal(rest.tests, `--not ${app.tests}`);
  assert.equal(rest.cargo, `--workspace ${app.tests.split(" ").map((name) => `--exclude ${name}`).join(" ")}`);

  // The parts of the full suite: every package, and every one of hub-app's own tests once.
  const named = parts.flatMap(({ cargo }) => [...cargo.matchAll(/-p (\S+)/g)].map(([, name]) => name));
  const others = parts.filter(({ cargo }) => cargo.startsWith("--workspace"));
  assert.equal(others.length, 1);
  assert.deepEqual([...others[0].cargo.matchAll(/--exclude (\S+)/g)].map(([, name]) => name).sort(), [...new Set(named)].sort());
  const library = parts.filter(({ cargo }) => cargo === "-p hub-app --lib");
  const takes = ({ tests }, name) => tests.startsWith("--skip")
    ? !tests.split(/ ?--skip /).filter(Boolean).some((filter) => name.includes(filter))
    : tests.split(" ").some((filter) => name.includes(filter));
  for (const { name } of packages.get("hub-app")) {
    assert.equal(library.filter((part) => takes(part, name)).length, 1, name);
  }
  assert.ok(parts.some(({ cargo }) => cargo === "-p hub-app --test '*'"));
  const full = readFileSync(new URL("../.github/workflows/windows-full.yml", import.meta.url), "utf8");
  assert.match(full, new RegExp(`options: \\[all, ${parts.map(({ part }) => part).join(", ")}\\]`));
});
