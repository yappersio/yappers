// The first job of .github/workflows/release.yml: everything that can be refused before a
// build minute is spent. Usage: node scripts/release-preflight.mjs v0.0.3
// CONFIGURED_SECRETS is a JSON object of secret name -> whether it is set, never a value;
// RELEASE_NOTES is the notes input.
import { appendFileSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { ANDROID_NOTES_LIMIT } from "./release-artifact-check.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

const REQUIRED_SECRETS = [
  "APPLE_CERTIFICATE", "APPLE_CERTIFICATE_PASSWORD", "APPLE_PROVISIONING_PROFILE",
  "TAURI_SIGNING_PRIVATE_KEY", "TAURI_SIGNING_PRIVATE_KEY_PASSWORD",
  "ANDROID_KEYSTORE", "ANDROID_KEYSTORE_PASSWORD", "ANDROID_KEY_ALIAS", "ANDROID_KEY_PASSWORD",
  "GOOGLE_SERVICES_JSON", "RELEASES_TOKEN",
];
// Notarization needs one complete set; the App Store Connect key wins when both are there.
const NOTARY_SECRETS = [
  ["APPLE_API_KEY_P8", "APPLE_API_KEY_ID", "APPLE_API_ISSUER"],
  ["APPLE_ID", "APPLE_APP_PASSWORD"],
];

export function secretProblems(configured) {
  const problems = REQUIRED_SECRETS.filter((name) => configured[name] !== true)
    .map((name) => `secret ${name} is not set`);
  if (!NOTARY_SECRETS.some((set) => set.every((name) => configured[name] === true))) {
    problems.push(`notarization needs ${NOTARY_SECRETS.map((set) => set.join(" + ")).join(", or ")}`);
  }
  return problems;
}

export function versionProblems(tag, read = (file) => readFileSync(path.join(root, file), "utf8")) {
  if (!/^v\d+\.\d+\.\d+$/.test(tag)) return [`tag must look like v0.0.3, not "${tag}"`];
  const version = tag.slice(1);
  const lock = JSON.parse(read("apps/desktop/package-lock.json"));
  const cargo = (file) => /^\[package\][^[]*?^version = "([^"]+)"/ms.exec(read(file))?.[1];
  const sources = {
    "tauri.conf.json": JSON.parse(read("apps/desktop/src-tauri/tauri.conf.json")).version,
    "package.json": JSON.parse(read("apps/desktop/package.json")).version,
    "package-lock.json": lock.version,
    "package-lock.json root package": lock.packages[""].version,
    "src-tauri/Cargo.toml": cargo("apps/desktop/src-tauri/Cargo.toml"),
    "Cargo.lock hub-desktop": /^name = "hub-desktop"\r?\nversion = "([^"]+)"/m.exec(read("Cargo.lock"))?.[1],
    // The release's VERSION file and the server update signatures carry this one.
    "yappers-server/Cargo.toml": cargo("apps/yappers-server/Cargo.toml"),
  };
  const problems = Object.entries(sources).filter(([, found]) => found !== version)
    .map(([file, found]) => `${file} has version ${found}, the tag says ${version}`);
  // Android takes its version from tauri.conf.json; the built APK is checked again at the end.
  const gradle = read("apps/desktop/src-tauri/gen/android/app/build.gradle.kts");
  if (!/versionName = appVersion\b/.test(gradle) || !/versionCode = appVersionCode\.toInt\(\)/.test(gradle)) {
    problems.push("Android's build.gradle.kts no longer takes its version from tauri.conf.json");
  }
  return problems;
}

/** The workflow ends the notes with a newline before they reach latest.json. */
export function notesProblems(notes) {
  if (!notes.trim()) return ["the release notes are empty"];
  return notes.length + 1 > ANDROID_NOTES_LIMIT
    ? [`the release notes have ${notes.length} characters; Android updates refuse ${ANDROID_NOTES_LIMIT} or more`] : [];
}

export function updaterProblems(updater) {
  const problems = [];
  if (!updater.pubkey) problems.push("tauri.conf.json has no updater public key");
  if (updater.dangerousInsecureTransportProtocol) problems.push("releases require HTTPS updates");
  if (!releasesRepository(updater)) problems.push("the updater endpoint is not a GitHub latest.json");
  return problems;
}

function releasesRepository(updater) {
  return /^https:\/\/github\.com\/([^/]+\/[^/]+)\/releases\/latest\/download\/latest\.json$/
    .exec(updater.endpoints[0] ?? "")?.[1];
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  const tag = process.argv[2] ?? "";
  const { updater } = JSON.parse(
    readFileSync(path.join(root, "apps/desktop/src-tauri/tauri.conf.json"), "utf8")).plugins;
  const problems = [
    ...versionProblems(tag),
    ...updaterProblems(updater),
    ...notesProblems(process.env.RELEASE_NOTES ?? ""),
    ...secretProblems(JSON.parse(process.env.CONFIGURED_SECRETS ?? "{}")),
  ];
  for (const problem of problems) console.log(`::error::${problem}`);
  if (problems.length > 0) process.exit(1);
  const outputs = {
    version: tag.slice(1),
    releases_repo: releasesRepository(updater),
    // Every updater signature of this run must be newer than this.
    started_at: Math.floor(Date.now() / 1000),
  };
  const lines = Object.entries(outputs).map(([name, value]) => `${name}=${value}\n`).join("");
  if (process.env.GITHUB_OUTPUT) appendFileSync(process.env.GITHUB_OUTPUT, lines);
  process.stdout.write(lines);
}
