// The last gate of .github/workflows/release.yml, over the exact files the draft receives:
// the file list, updater signatures, the source commit inside every app package, the APK's
// signer, channel and version, the Windows provenance, and latest.json. Runs on Linux (dpkg-deb, rpm2cpio, cpio, 7z).
//   node scripts/release-artifact-check.mjs DIR --tag v0.0.3 --commit SHA --since EPOCH_SECONDS
//     --build-tools ANDROID_BUILD_TOOLS_DIR
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import crypto from "node:crypto";
import { readFileSync, readdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { parseArgs } from "node:util";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

/** `parseAndroidRelease` in apps/desktop/src/features/updates/updateModel.ts refuses more. */
export const ANDROID_NOTES_LIMIT = 32_768;

export const signedPackages = (version) => ({
  "windows-x86_64": `Yappers_${version}_x64-setup.exe`,
  "darwin-aarch64": "Yappers.app.tar.gz",
  "linux-x86_64": `Yappers_${version}_amd64.AppImage`,
  "linux-x86_64-deb": `Yappers_${version}_amd64.deb`,
  // Not the bundler's NAME-VERSION-RELEASE.ARCH.rpm, which installed apps refuse (signedVersions).
  "linux-x86_64-rpm": `Yappers_${version}_x86_64.rpm`,
});

/** The one Android package: latest.json has one entry, and the app no choice of architecture. */
const androidPackage = (version) => `Yappers_${version}_android_arm64.apk`;

/** Every file of a release: what the local release scripts made, and the self-host servers. */
export function releaseFiles(version) {
  const servers = ["x86_64", "aarch64"].flatMap((arch) => [
    `hub-mailbox-linux-${arch}`, `iroh-relay-linux-${arch}`, `iroh-dns-server-linux-${arch}`,
    `hub-push-gateway-linux-${arch}`, `yappers-server-${arch}-unknown-linux-gnu`,
  ]);
  const helpers = ["install.sh", "uninstall.sh", "time-sync.sh", "relay-node.sh", "yappers-relay"];
  return [
    ...Object.values(signedPackages(version)).flatMap((name) => [name, `${name}.sig`]),
    `Yappers_${version}_aarch64.dmg`, "yappers.exe.provenance.json",
    androidPackage(version),
    "latest.json", "SHA256SUMS.txt",
    ...servers, "hub-mailbox.service", "VERSION", "SHA256SUMS",
    ...helpers.map((name) => `selfhost-${name}`),
  ].sort();
}

/**
 * The versions every app since 0.0.2 reads from a signed file name; it installs a package only when
 * each equals the offered version. Same rule as `filename_versions` in
 * apps/desktop/src-tauri/src/update_commands/desktop/authenticity.rs.
 */
function signedVersions(name) {
  const stem = name.replace(/\.tar\.gz$/, "").replace(/\.(AppImage|app|exe|msi|zip|dmg|deb|rpm)$/, "");
  return stem.match(/\d+\.\d+\.\d+(?:(?!-setup)[-+][0-9A-Za-z.+-]*)?/g) ?? [];
}

/** Verifies a Tauri updater signature (base64 of a minisign file) made during this release. */
export function verifyUpdaterSignature({ pubkey, signature, data, name, version, since, now = Date.now() / 1000 }) {
  const lines = (text) => Buffer.from(text.trim(), "base64").toString("utf8").split(/\r?\n/);
  const publicKey = Buffer.from(lines(pubkey)[1] ?? "", "base64"); // algorithm 2, key id 8, key 32
  const [, encoded = "", comment = "", encodedGlobal = ""] = lines(signature);
  const signed = Buffer.from(encoded, "base64"); // algorithm 2, key id 8, signature 64
  assert.equal(publicKey.length, 42, "the updater public key is malformed");
  assert.equal(signed.length, 74, `${name}: the updater signature is malformed`);
  assert.equal(signed.subarray(0, 2).toString(), "ED", `${name}: not a prehashed minisign signature`);
  assert.ok(signed.subarray(2, 10).equals(publicKey.subarray(2, 10)), `${name}: signed with another key`);
  const key = crypto.createPublicKey({
    key: Buffer.concat([Buffer.from("302a300506032b6570032100", "hex"), publicKey.subarray(10)]),
    format: "der", type: "spki",
  });
  const digest = crypto.createHash("blake2b512").update(data).digest();
  assert.ok(crypto.verify(null, digest, key, signed.subarray(10)), `${name}: the signature does not match the file`);
  const trusted = comment.replace(/^trusted comment: /, "");
  assert.ok(
    crypto.verify(null, Buffer.concat([signed.subarray(10), Buffer.from(trusted)]), key,
      Buffer.from(encodedGlobal, "base64")),
    `${name}: the signature's trusted comment was changed`,
  );
  const [, timestamp, file] = /^timestamp:(\d+)\tfile:(.+)$/.exec(trusted) ?? [];
  assert.equal(file, name, `${name}: the signature names another file`);
  for (const read of signedVersions(file)) {
    assert.equal(read, version, `${name}: installed apps read version ${read} from this name and refuse it`);
  }
  assert.ok(Number(timestamp) >= since && Number(timestamp) <= now + 300,
    `${name}: the signature is not from this release run`);
}

export function checkApkSigner(printedCerts, expectedFingerprint) {
  const found = [...printedCerts.matchAll(/certificate SHA-256 digest: ([0-9a-f]{64})/g)].map((match) => match[1]);
  assert.deepEqual(found, [expectedFingerprint.replaceAll(":", "").toLowerCase()],
    "the APK is not signed with the release certificate alone");
}

export function checkApkBadging(badging, { version, abi }) {
  const [major, minor, patch] = version.split(".").map(Number);
  const identity = /^package: name='([^']*)' versionCode='(\d+)' versionName='([^']*)'/m.exec(badging);
  assert.deepEqual(identity?.slice(1), ["io.yappers.app", String(major * 1_000_000 + minor * 1_000 + patch), version],
    "the APK has another package name or version");
  assert.match(badging, new RegExp(`^native-code: '${abi}'\\s*$`, "m"), `the APK is not built for ${abi} alone`);
  // Only the direct channel installs its own updates; the Play manifest lacks this permission.
  assert.match(badging, /^uses-permission: name='android\.permission\.REQUEST_INSTALL_PACKAGES'/m,
    "the APK is not a direct-channel build");
  assert.doesNotMatch(badging, /application-debuggable/, "the APK is debuggable");
}

export function checkManifest(manifest, { version, repository, signatures, apkSha256 }) {
  const url = (name) => `https://github.com/${repository}/releases/download/v${version}/${name}`;
  assert.equal(manifest.version, version, "latest.json has another version");
  assert.deepEqual(manifest.platforms, Object.fromEntries(
    Object.entries(signedPackages(version)).map(([platform, name]) =>
      [platform, { url: url(name), signature: signatures[name] }])),
  "latest.json does not match the release files");
  const { notes, ...android } = manifest.android ?? {};
  assert.deepEqual(android, { version, url: url(androidPackage(version)), sha256: apkSha256 },
    "latest.json does not match the APK");
  assert.ok(typeof notes === "string" && notes.length <= ANDROID_NOTES_LIMIT, "Android refuses these notes");
}

/** Checks that the provenance names the executable the installer puts on disk, and this commit. */
export function checkProvenance(provenance, installed, commit) {
  assert.equal(provenance.sourceSha, commit, "the Windows provenance names another commit");
  assert.equal(provenance.clean, true, "the Windows build was not from a clean checkout");
  assert.equal(provenance.binarySha256, sha256(installed), "the Windows provenance names another executable");
}

const sha256 = (bytes) => crypto.createHash("sha256").update(bytes).digest("hex");

/** Shell commands that write the app's executable from package "$1" to stdout. */
const EXTRACT = [
  [/-setup\.exe$/, '7z e -so "$1" yappers.exe'],
  [/\.app\.tar\.gz$/, 'tar -xzOf "$1" Yappers.app/Contents/MacOS/yappers'],
  [/\.AppImage$/, 'file=$(realpath "$1"); chmod +x "$file"; cd "$(mktemp -d)"; '
    + '"$file" --appimage-extract usr/bin/yappers >&2; cat squashfs-root/usr/bin/yappers'],
  [/\.deb$/, 'dpkg-deb --fsys-tarfile "$1" | tar -xO --wildcards "*usr/bin/yappers"'],
  // rpm2cpio writes the whole payload of Tauri's rpm and still ends with 1, so rpm's own digest
  // check says whether the package is intact.
  [/\.rpm$/, 'rpm -K --nosignature "$1" >&2; { rpm2cpio "$1" || true; } | cpio --quiet -i --to-stdout "*usr/bin/yappers"'],
  [/\.apk$/, 'unzip -p "$1" lib/arm64-v8a/libhub_desktop_lib.so'],
];

/** The bytes of the app's executable inside a package. */
export function extractApp(file) {
  const name = path.basename(file);
  const script = EXTRACT.find(([pattern]) => pattern.test(name))[1];
  const result = spawnSync("bash", ["-eo", "pipefail", "-c", script, "bash", file], { maxBuffer: 2 ** 30 });
  assert.equal(result.status, 0, `${name}: cannot read the app inside: ${result.error ?? result.stderr}`);
  return result.stdout;
}

export function checkEmbeddedCommit(file, commit) {
  assert.ok(extractApp(file).includes(commit), `${path.basename(file)}: the app inside was not built from ${commit}`);
}

function androidTool(directory, name, args) {
  const windows = process.platform === "win32";
  const tool = path.join(directory, windows && name === "apksigner" ? "apksigner.bat" : name);
  const result = spawnSync(windows ? `"${tool}"` : tool, args, { encoding: "utf8", shell: windows, maxBuffer: 2 ** 26 });
  assert.equal(result.status, 0, `${name} failed: ${result.error ?? result.stderr}`);
  return result.stdout;
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  const { values, positionals: [directory] } = parseArgs({
    allowPositionals: true,
    options: Object.fromEntries(["tag", "commit", "since", "build-tools"].map((name) => [name, { type: "string" }])),
  });
  const version = values.tag.slice(1);
  assert.match(values.commit, /^[0-9a-f]{40}$/);
  assert.match(values.since, /^\d+$/);
  const at = (name) => path.join(directory, name);
  const done = (message) => console.log(`ok: ${message}`);

  assert.deepEqual(readdirSync(directory).sort(), releaseFiles(version), "missing or unexpected release files");
  done("the release has exactly the expected files");

  const { updater } = JSON.parse(
    readFileSync(path.join(root, "apps/desktop/src-tauri/tauri.conf.json"), "utf8")).plugins;
  const signatures = {};
  for (const name of Object.values(signedPackages(version))) {
    signatures[name] = readFileSync(at(`${name}.sig`), "utf8").trim();
    verifyUpdaterSignature({
      pubkey: updater.pubkey, signature: signatures[name], data: readFileSync(at(name)), name, version,
      since: Number(values.since),
    });
    done(`${name} has a fresh updater signature`);
  }

  checkProvenance(JSON.parse(readFileSync(at("yappers.exe.provenance.json"), "utf8")),
    extractApp(at(signedPackages(version)["windows-x86_64"])), values.commit);
  done("the Windows provenance names the installed executable");
  for (const name of [...Object.values(signedPackages(version)), androidPackage(version)]) {
    checkEmbeddedCommit(at(name), values.commit);
    done(`${name} was built from ${values.commit}`);
  }

  // The app link file names the one certificate installed apps accept updates from.
  const [{ target }] = JSON.parse(readFileSync(path.join(root, "deploy/android/assetlinks.json"), "utf8"));
  assert.equal(target.sha256_cert_fingerprints.length, 1, "assetlinks.json must name one certificate");
  const apk = androidPackage(version);
  checkApkSigner(androidTool(values["build-tools"], "apksigner", ["verify", "--print-certs", at(apk)]),
    target.sha256_cert_fingerprints[0]);
  checkApkBadging(androidTool(values["build-tools"], "aapt2", ["dump", "badging", at(apk)]), { version, abi: "arm64-v8a" });
  done(`${apk} is the signed direct-channel release`);

  checkManifest(JSON.parse(readFileSync(at("latest.json"), "utf8")), {
    version, signatures,
    repository: new URL(updater.endpoints[0]).pathname.split("/").slice(1, 3).join("/"),
    apkSha256: sha256(readFileSync(at(apk))),
  });
  done("latest.json matches the files");
}
