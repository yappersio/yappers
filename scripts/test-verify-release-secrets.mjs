// node --test scripts/test-verify-release-secrets.mjs   (Windows PowerShell only)
// Runs verify-release-secrets.ps1 over throwaway keys made here and deleted again, against a made-up
// checkout and stand-ins for the web. keytool and the tauri CLI are the real, installed ones; the
// cases that need them are skipped without them. No network.
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import crypto from "node:crypto";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { after, before, test } from "node:test";
import { fileURLToPath } from "node:url";

const scripts = path.dirname(fileURLToPath(import.meta.url));
const skip = process.platform !== "win32";
const powershell = path.join(process.env.SystemRoot ?? "", "System32", "WindowsPowerShell", "v1.0", "powershell.exe");
const firstFile = (candidates) => candidates.find((file) => file && existsSync(file));
const keytool = skip ? undefined : firstFile([
  process.env.JAVA_HOME && path.join(process.env.JAVA_HOME, "bin", "keytool.exe"),
  path.join(process.env.ProgramFiles, "Android", "Android Studio", "jbr", "bin", "keytool.exe")]);
const tauri = skip ? undefined : firstFile([path.dirname(scripts),
  path.dirname(execFileSync("git", ["-C", scripts, "rev-parse", "--path-format=absolute", "--git-common-dir"], { encoding: "utf8" }).trim())]
  .map((checkout) => path.join(checkout, "apps", "desktop", "node_modules", "@tauri-apps", "cli", "tauri.js")));

const TEAM = "P2U76XY7TY", BUNDLE = `${TEAM}.io.yappers.app.beta`;
const PASSWORDS = { p12: "fake p12 pässword", updater: "fake-updater-password", store: "fake-store-password", key: "fake-key-password" };
let root, made;

// Certificates, profiles and the recording wrapper, by the same .NET the script uses.
const MAKE = String.raw`
param($Out, $Password)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Security
$now = [DateTimeOffset]::UtcNow
function New-Certificate($Name, $Unit, $Until) {
    $rsa = New-Object Security.Cryptography.RSACng(2048)
    $request = New-Object Security.Cryptography.X509Certificates.CertificateRequest("CN=$Name, OU=$Unit, O=Fake", $rsa, [Security.Cryptography.HashAlgorithmName]::SHA256, [Security.Cryptography.RSASignaturePadding]::Pkcs1)
    $request.CreateSelfSigned($now.AddDays(-20), $now.AddDays($Until))
}
function Save-P12($Certificate, $File) { [IO.File]::WriteAllBytes("$Out\$File", $Certificate.Export("Pfx", $Password)) }
function Save-Profile($File, $Application, $Until, $Listed, $Team = "${TEAM}") {
    $plist = '<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd"><plist version="1.0"><dict>' +
        "<key>Name</key><string>Fake ${BUNDLE}</string><key>DeveloperCertificates</key><array><data>$([Convert]::ToBase64String($Listed.RawData))</data></array>" +
        "<key>Entitlements</key><dict><key>com.apple.application-identifier</key><string>$Application</string></dict>" +
        "<key>ExpirationDate</key><date>$($now.AddDays($Until).ToString('yyyy-MM-ddTHH:mm:ssZ'))</date><key>TeamIdentifier</key><array><string>$Team</string></array></dict></plist>"
    $cms = New-Object Security.Cryptography.Pkcs.SignedCms((New-Object Security.Cryptography.Pkcs.ContentInfo(, [Text.Encoding]::UTF8.GetBytes($plist))))
    $signer = New-Object Security.Cryptography.Pkcs.CmsSigner($good); $signer.IncludeOption = "EndCertOnly"
    $cms.ComputeSignature($signer); [IO.File]::WriteAllBytes("$Out\$File", $cms.Encode())
}
$good = New-Certificate "Developer ID Application: Fake (${TEAM})" "${TEAM}" 30
$other = New-Certificate "Developer ID Application: Fake (${TEAM})" "${TEAM}" 30
Save-P12 $good "good.p12"; Save-P12 $other "other.p12"
Save-P12 (New-Certificate "Apple Development: Fake (${TEAM})" "${TEAM}" 30) "development.p12"
Save-P12 (New-Certificate "Developer ID Application: Fake (OTHERTEAM1)" "OTHERTEAM1" 30) "team.p12"
Save-P12 (New-Certificate "Developer ID Application: Fake (${TEAM})" "${TEAM}" -5) "expired.p12"
Save-P12 (New-Object Security.Cryptography.X509Certificates.X509Certificate2(, $good.RawData)) "nokey.p12"
Save-Profile "good.provisionprofile" "${BUNDLE}" 30 $good
Save-Profile "app.provisionprofile" "${TEAM}.io.other" 30 $good
Save-Profile "team.provisionprofile" "${BUNDLE}" 30 $good "OTHERTEAM1"
Save-Profile "expired.provisionprofile" "${BUNDLE}" -5 $good
# Writes its command line to ARGS_LOG, then is the program named in <itself>.real.
Add-Type -OutputAssembly "$Out\recorder.exe" -OutputType ConsoleApplication -TypeDefinition @'
using System; using System.Diagnostics; using System.IO;
class Recorder { static int Main() {
  string line = Environment.CommandLine; lock (typeof(Recorder)) File.AppendAllText(Environment.GetEnvironmentVariable("ARGS_LOG"), line + "\n");
  int end = line.StartsWith("\"") ? line.IndexOf('"', 1) + 1 : line.IndexOf(' ');
  string self = System.Reflection.Assembly.GetExecutingAssembly().Location;
  var start = new ProcessStartInfo(File.ReadAllText(self + ".real"), end <= 0 || end >= line.Length ? "" : line.Substring(end)); start.UseShellExecute = false;
  using (var process = Process.Start(start)) { process.WaitForExit(); return process.ExitCode; } } }
'@
`;

// Passes a stand-in for the web to the script: answers from ANSWERS, requests to REQUESTS.
// In Turkish, whose "I" a case-insensitive [A-Z] does not match: the language of the owner's Windows.
const WRAPPER = `param($Script, $Folder, $Checkout)
[Threading.Thread]::CurrentThread.CurrentCulture = [cultureinfo]$(if ($env:CULTURE) { $env:CULTURE } else { "tr-TR" })
& $Script -From $Folder -Repository $Checkout -Request {
    param($Url, $Headers)
    [IO.File]::AppendAllText($env:REQUESTS, (ConvertTo-Json @{ url = $Url; headers = $Headers } -Compress) + [Environment]::NewLine)
    $answer = ([IO.File]::ReadAllText($env:ANSWERS) | ConvertFrom-Json).$(([uri]$Url).Host)
    $received = @{}; foreach ($header in $answer.Headers.PSObject.Properties) { $received[$header.Name] = $header.Value }
    @{ Status = $answer.Status; Body = $answer.Body; Headers = $received }
}
exit $LASTEXITCODE
`;

const withoutPath = () => Object.fromEntries(Object.entries(process.env).filter(([name]) => !/^(path|java_home|te?mp|gh_.*|github_.*|tauri_.*)$/i.test(name)));
const tool = (file, args, env = {}) => execFileSync(file, args, { env: { ...process.env, ...env }, stdio: ["ignore", "pipe", "pipe"], windowsHide: true });

before(() => {
  if (skip) return;
  root = mkdtempSync(path.join(os.tmpdir(), "verify-secrets-"));
  made = path.join(root, "made");
  mkdirSync(made);
  writeFileSync(path.join(root, "make.ps1"), `\ufeff${MAKE}`);
  writeFileSync(path.join(root, "wrapper.ps1"), WRAPPER);
  tool(powershell, ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", path.join(root, "make.ps1"), "-Out", made, "-Password", PASSWORDS.p12]);
  const pair = crypto.generateKeyPairSync("ec", { namedCurve: "P-256" });
  writeFileSync(path.join(made, "good.p8"), pair.privateKey.export({ type: "pkcs8", format: "pem" }));
  writeFileSync(path.join(made, "api.pub"), pair.publicKey.export({ type: "spki", format: "pem" }));
  writeFileSync(path.join(made, "rsa.p8"), crypto.generateKeyPairSync("rsa", { modulusLength: 2048 }).privateKey.export({ type: "pkcs8", format: "pem" }));
  if (keytool) {
    const env = { STORE: PASSWORDS.store, KEY: PASSWORDS.key };
    for (const name of ["good", "other"]) {
      tool(keytool, ["-genkeypair", "-alias", "fakealias", "-keyalg", "RSA", "-keysize", "2048", "-dname", "CN=Fake", "-validity", "30",
        "-storetype", "JKS", "-keystore", path.join(made, `${name}.jks`), "-storepass:env", "STORE", "-keypass:env", "KEY"], env);
    }
  }
  if (tauri) for (const name of ["good", "other"]) {
    tool(process.execPath, [tauri, "signer", "generate", "--ci", "-p", PASSWORDS.updater, "-w", path.join(made, `${name}.key`)]);
  }

  // The made-up checkout: the public halves of those keys.
  const checkout = path.join(root, "checkout"), config = path.join(checkout, "apps", "desktop", "src-tauri");
  mkdirSync(path.join(config, "gen", "android", "app"), { recursive: true });
  mkdirSync(path.join(checkout, "apps", "site", "src", "contact"), { recursive: true });
  writeFileSync(path.join(config, "tauri.conf.json"), JSON.stringify({ identifier: "io.yappers.app", plugins: { updater: {
    pubkey: tauri ? readFileSync(path.join(made, "good.key.pub"), "utf8").trim() : "none",
    endpoints: ["https://github.com/yappersio/yappers-releases/releases/latest/download/latest.json"] } } }));
  writeFileSync(path.join(config, "tauri.macos-beta.conf.json"), JSON.stringify({ identifier: "io.yappers.app.beta" }));
  writeFileSync(path.join(config, "gen", "android", "app", "build.gradle.kts"),
    'android {\n    defaultConfig {\n        applicationId = providers.gradleProperty("hubUpdaterTestApplicationId").orNull ?: "io.yappers.app"\n    }\n}\n');
  const certificate = keytool ? tool(keytool, ["-exportcert", "-alias", "fakealias", "-keystore", path.join(made, "good.jks"), "-storepass:env", "STORE"], { STORE: PASSWORDS.store }) : Buffer.alloc(1);
  const fingerprint = crypto.createHash("sha256").update(certificate).digest("hex").toUpperCase().match(/../g).join(":");
  writeFileSync(path.join(checkout, "apps", "site", "src", "contact", "assetlinks.json"), JSON.stringify([{ target: { sha256_cert_fingerprints: [fingerprint] } }]));
  cpSync(checkout, path.join(root, "checkout-without-cli"), { recursive: true });
  if (tauri) {
    const cli = path.join(checkout, "apps", "desktop", "node_modules", "@tauri-apps", "cli");
    mkdirSync(cli, { recursive: true });
    writeFileSync(path.join(cli, "tauri.js"), `require(${JSON.stringify(tauri)});\n`);
  }

  // node and keytool as the script finds them: the recorder in front of the real ones.
  for (const [folder, name, real] of [["path", "node.exe", process.execPath], [path.join("jdk", "bin"), "keytool.exe", keytool]]) {
    mkdirSync(path.join(root, folder), { recursive: true });
    if (!real) continue;
    cpSync(path.join(made, "recorder.exe"), path.join(root, folder, name));
    writeFileSync(path.join(root, folder, `${name}.real`), real);
  }
});
after(() => { if (root) rmSync(root, { recursive: true, force: true }); });

const google = (name) => JSON.stringify({ client: [{ client_info: { android_client_info: { package_name: name } } }], note: "io.yappers.app" });
const good = () => ({
  "any name.p12": readFileSync(path.join(made, "good.p12")), "APPLE_CERTIFICATE_PASSWORD.txt": `${PASSWORDS.p12}\r\n`,
  "any.provisionprofile": readFileSync(path.join(made, "good.provisionprofile")),
  "AuthKey_FAKEKEYID1.p8": readFileSync(path.join(made, "good.p8")), "APPLE_API_KEY_ID.txt": "FAKEKEYID1", "APPLE_API_ISSUER.txt": "fake-issuer-id",
  "APPLE_ID.txt": "REPLACE_ME", "APPLE_APP_PASSWORD.txt": "REPLACE_ME",
  "updater.key": tauri ? readFileSync(path.join(made, "good.key")) : "REPLACE_ME", "TAURI_SIGNING_PRIVATE_KEY_PASSWORD.txt": PASSWORDS.updater,
  "any.jks": keytool ? readFileSync(path.join(made, "good.jks")) : "REPLACE_ME", "ANDROID_KEYSTORE_PASSWORD.txt": PASSWORDS.store,
  "ANDROID_KEY_ALIAS.txt": "FakeAlias", "ANDROID_KEY_PASSWORD.txt": PASSWORDS.key,
  "google-services.json": google("io.yappers.app"), "RELEASES_TOKEN.txt": "fake-releases-token",
});
const APPLE = "api.appstoreconnect.apple.com", GITHUB = "api.github.com";
const ACCEPTED = {
  [APPLE]: { Status: 200, Body: "{}", Headers: {} },
  [GITHUB]: { Status: 200, Body: JSON.stringify({ permissions: { push: true } }), Headers: { "github-authentication-token-expiration": "2027-03-01 10:00:00 UTC" } },
};

let runs = 0;
/** Runs the script over the good folder with `changes` (null removes a file) and returns its lines by check. */
async function verify(changes = {}, { answers = {}, checkout = "checkout", tools = true } = {}) {
  const place = path.join(root, `run ${++runs}`), at = (name) => path.join(place, name);
  for (const name of ["folder", "temp", "program files"]) mkdirSync(at(name), { recursive: true });
  const files = Object.entries({ ...good(), ...changes }).filter(([, content]) => content !== null);
  for (const [name, content] of files) writeFileSync(path.join(at("folder"), name), content);
  writeFileSync(at("args.txt"), "");
  writeFileSync(at("requests.txt"), "");
  writeFileSync(at("answers.json"), JSON.stringify({ ...ACCEPTED, ...answers }));
  const env = {
    ...withoutPath(), TEMP: at("temp"), TMP: at("temp"), ARGS_LOG: at("args.txt"), REQUESTS: at("requests.txt"), ANSWERS: at("answers.json"),
    PATH: [tools ? path.join(root, "path") : at("program files"), path.join(process.env.SystemRoot, "System32")].join(";"),
    ...(tools && keytool ? { JAVA_HOME: path.join(root, "jdk") } : {}), ProgramFiles: at("program files"), ProgramW6432: at("program files"),
  };
  const child = spawn(powershell, ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", path.join(root, "wrapper.ps1"),
    path.join(scripts, "verify-release-secrets.ps1"), at("folder"), path.join(root, checkout)], { env, windowsHide: true });
  let output = "";
  for (const stream of [child.stdout, child.stderr]) stream.setEncoding("utf8").on("data", (text) => { output += text; });
  const status = await new Promise((resolve) => child.on("close", resolve));
  const args = readFileSync(at("args.txt"), "utf8"), requests = readFileSync(at("requests.txt"), "utf8").split(/\r?\n/).filter(Boolean).map((line) => JSON.parse(line));

  // Whatever the outcome: one line per check, no value in it or on a command line, nothing left behind.
  const lines = output.split(/\r?\n/).filter(Boolean);
  for (const line of lines) assert.match(line, /^(OK     |FAIL   |SKIPPED) {1,2}[A-Z][^:]+: ./, output);
  assert.equal(lines.length, 8, output);
  for (const [name, content] of files) {
    const text = content.toString("latin1").trim(), typed = content.toString().trim();
    if (text === "REPLACE_ME" || name.endsWith(".json")) continue;
    for (const value of [text, typed, Buffer.from(content).toString("base64")]) {
      assert.ok(!output.includes(value), `${name} was printed`);
      assert.ok(!args.toLowerCase().includes(value.toLowerCase()), `${name} was an argument`);
    }
    assert.ok(!output.includes(name), `the file name ${name} was printed`);
    assert.deepEqual(readFileSync(path.join(at("folder"), name)), Buffer.from(content), `${name} was changed`);
  }
  assert.deepEqual(readdirSync(at("temp")), [], "temporary files were left behind");
  assert.equal(readdirSync(at("folder")).length, files.length);
  assert.equal(status, lines.some((line) => line.startsWith("FAIL")) ? 1 : 0, output);
  const result = Object.fromEntries(lines.map((line) => { const [, state, what, reason] = /^(\S+) +([^:]+): (.*)$/.exec(line); return [what, `${state} ${reason}`]; }));
  return { result, status, args, requests };
}
const check = (result, expected) => { for (const [what, pattern] of Object.entries(expected)) assert.match(result[what], pattern, what); };
const needs = (...tools) => ({ skip: skip || (tools.some((found) => !found) && "keytool or the tauri CLI is not installed") });

test("the right values pass, each proven by use", needs(keytool, tauri), async () => {
  const { result, status, args, requests } = await verify();
  assert.equal(status, 0, JSON.stringify(result));
  check(result, {
    "Apple certificate": /^OK .*Developer ID Application, team P2U76XY7TY, expires \d{4}-\d\d-\d\d$/,
    "Apple provisioning profile": /^OK for P2U76XY7TY\.io\.yappers\.app\.beta, lists the certificate/,
    "App Store Connect key": /^OK /, "Apple ID": /^SKIPPED not needed/, "Updater key": /^OK signs/,
    "Android keystore": /^OK .* release key [0-9A-F:]{5}\.\.\.[0-9A-F:]{5}$/, "Google services file": /^OK .* io\.yappers\.app$/,
    "Releases token": /^OK may push to yappersio\/yappers-releases, expires 2027-03-01$/,
  });
  // The recorder really saw them: sign, verify, list and copy.
  for (const part of ["signer sign", "verify-updater-signature.mjs", "-list", "-importkeystore"]) assert.ok(args.includes(part), part);

  const [apple, github] = requests;
  assert.equal(apple.url, "https://api.appstoreconnect.apple.com/v1/apps?limit=1");
  const [header, payload, signature] = apple.headers.Authorization.replace("Bearer ", "").split(".");
  const decode = (part) => JSON.parse(Buffer.from(part, "base64url"));
  assert.deepEqual(decode(header), { alg: "ES256", kid: "FAKEKEYID1", typ: "JWT" });
  const { iat, exp, ...claims } = decode(payload);
  assert.deepEqual(claims, { iss: "fake-issuer-id", aud: "appstoreconnect-v1" });
  assert.equal(exp - iat, 600);
  assert.ok(Math.abs(iat - Date.now() / 1000) < 120);
  assert.ok(crypto.verify("sha256", Buffer.from(`${header}.${payload}`),
    { key: readFileSync(path.join(made, "api.pub")), dsaEncoding: "ieee-p1363" }, Buffer.from(signature, "base64url")), "the token is signed by the .p8");
  assert.deepEqual(github, { url: "https://api.github.com/repos/yappersio/yappers-releases", headers: { Authorization: "Bearer fake-releases-token" } });
  assert.equal(requests.length, 2);
});

test("a wrong value fails its own check", needs(keytool, tauri), async () => {
  const file = (name) => readFileSync(path.join(made, name));
  const cases = [
    [{ "APPLE_CERTIFICATE_PASSWORD.txt": "mistyped-p12", "TAURI_SIGNING_PRIVATE_KEY_PASSWORD.txt": "mistyped-updater", "ANDROID_KEYSTORE_PASSWORD.txt": "mistyped-store", "google-services.json": google("io.other") },
      { answers: { [APPLE]: { Status: 401, Body: "", Headers: {} }, [GITHUB]: { Status: 401, Body: "", Headers: {} } } }, {
        "Apple certificate": /^FAIL .*does not open with this password/, "Apple provisioning profile": /^FAIL not compared/,
        "App Store Connect key": /^FAIL .*401/, "Updater key": /^FAIL .*does not open with this password/,
        "Android keystore": /^FAIL .*keystore does not open/, "Google services file": /^FAIL .*no client for io\.yappers\.app/, "Releases token": /^FAIL .*401/ }],
    [{ "any name.p12": file("development.p12"), "updater.key": file("other.key"), "ANDROID_KEY_ALIAS.txt": "otheralias", "google-services.json": '"io.yappers.app" is not all of a JSON file, which is refused here' },
      { answers: { [APPLE]: { Status: 403, Body: "", Headers: {} }, [GITHUB]: { Status: 200, Body: JSON.stringify({ permissions: { push: false } }), Headers: {} } } }, {
        "Apple certificate": /^FAIL .*not a Developer ID Application/, "App Store Connect key": /^FAIL .*403/, "Updater key": /^FAIL .*not the key of the public key/,
        "Android keystore": /^FAIL .*no key under this alias/, "Google services file": /^FAIL .*not valid JSON/, "Releases token": /^FAIL .*may not push/ }],
    [{ "any name.p12": file("team.p12"), "any.jks": file("other.jks"), "any.provisionprofile": file("app.provisionprofile") },
      { answers: { [APPLE]: { Status: 0, Body: "", Headers: {} }, [GITHUB]: { Status: 404, Body: "", Headers: {} } } }, {
        "Apple certificate": /^FAIL .*team P2U76XY7TY/, "Apple provisioning profile": /^FAIL .*not for P2U76XY7TY\.io\.yappers\.app\.beta/,
        "App Store Connect key": /^FAIL not proven/, "Android keystore": /^FAIL .*not the release key/, "Releases token": /^FAIL .*404/ }],
    [{ "any name.p12": file("expired.p12"), "any.provisionprofile": file("expired.provisionprofile"), "AuthKey_FAKEKEYID1.p8": file("rsa.p8"), "ANDROID_KEY_PASSWORD.txt": "mistyped-key" },
      { answers: { [GITHUB]: { Status: 0, Body: "", Headers: {} } } }, {
        "Apple certificate": /^FAIL .*expired on/, "Apple provisioning profile": /^FAIL .*expired on/, "App Store Connect key": /^FAIL .*not an App Store Connect key/,
        "Android keystore": /^FAIL .*does not open with ANDROID_KEY_PASSWORD/, "Releases token": /^FAIL not proven/ }],
    [{ "any name.p12": file("nokey.p12"), "any.provisionprofile": file("team.provisionprofile") }, {}, {
      "Apple certificate": /^FAIL .*no private key/, "Apple provisioning profile": /^FAIL .*team P2U76XY7TY/ }],
    // The profile is right, but made for another certificate than the one in the .p12.
    [{ "any name.p12": file("other.p12") }, {}, { "Apple certificate": /^OK /, "Apple provisioning profile": /^FAIL .*does not list the certificate/ }],
    [{ "any.provisionprofile": `not a profile, but it names ${BUNDLE}, which is all a glance shows`, "second.p12": file("other.p12") }, {}, {
      "Apple certificate": /^FAIL APPLE_CERTIFICATE: more than one file/, "Apple provisioning profile": /^FAIL .*not a signed provisioning profile/ }],
  ];
  const outcomes = [];
  for (let at = 0; at < cases.length; at += 3) outcomes.push(...await Promise.all(cases.slice(at, at + 3).map(([changes, options]) => verify(changes, options))));
  outcomes.forEach(({ result, status }, index) => { assert.equal(status, 1); check(result, cases[index][2]); });
});

test("a value that is not filled fails, and one notarization set is enough", { skip }, async () => {
  const nothing = Object.fromEntries(Object.keys(good()).map((name) => [name, "REPLACE_ME with it"]));
  const login = { "APPLE_ID.txt": "fake@example.invalid", "APPLE_APP_PASSWORD.txt": "fake-app-password" };
  const noKey = { "AuthKey_FAKEKEYID1.p8": null, "APPLE_API_KEY_ID.txt": "REPLACE_ME", "APPLE_API_ISSUER.txt": "REPLACE_ME" };
  const [empty, withLogin, half] = await Promise.all([verify(nothing), verify({ ...noKey, ...login }), verify({ "APPLE_API_ISSUER.txt": "REPLACE_ME", ...login })]);
  check(empty.result, {
    "Apple certificate": /^FAIL not filled: APPLE_CERTIFICATE, APPLE_CERTIFICATE_PASSWORD$/, "App Store Connect key": /^FAIL not filled: .*, or APPLE_ID and APPLE_APP_PASSWORD$/,
    "Apple ID": /^SKIPPED not filled$/, "Android keystore": /^FAIL not filled/, "Releases token": /^FAIL not filled: RELEASES_TOKEN$/,
  });
  assert.deepEqual(empty.requests, []);
  check(withLogin.result, { "App Store Connect key": /^SKIPPED .*Apple ID is used/, "Apple ID": /^SKIPPED only notarytool on a Mac/ });
  check(half.result, { "App Store Connect key": /^FAIL not filled: APPLE_API_ISSUER$/ });
});

test("a missing tool is named, not guessed around", needs(keytool, tauri), async () => {
  const [bare, withoutCli] = await Promise.all([verify({}, { tools: false }), verify({}, { checkout: "checkout-without-cli" })]);
  assert.equal(bare.status, 0);
  check(bare.result, { "Updater key": /^SKIPPED Node\.js is not installed/, "Android keystore": /^SKIPPED keytool not found/, "Apple certificate": /^OK / });
  check(withoutCli.result, { "Updater key": /^SKIPPED the tauri CLI is not installed/, "Android keystore": /^OK / });
});

test("the real request sends the header, follows nothing and reports every answer", { skip }, async () => {
  const seen = [];
  const server = http.createServer((request, response) => {
    seen.push([request.url, request.headers.authorization, request.headers["user-agent"]]);
    const status = Number(request.url.slice(1));
    response.writeHead(status, { "github-authentication-token-expiration": "2027-03-01", ...(status === 302 ? { location: "/200" } : {}) }).end(`body ${status}`);
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const base = `http://127.0.0.1:${server.address().port}`;
  const probe = `. '${path.join(scripts, "release-secrets.ps1")}'; foreach ($url in '${base}/200','${base}/401','${base}/302','http://127.0.0.1:1/') {
    $a = Invoke-WebGet $url @{ Authorization = 'Bearer fake' }; "$($a.Status)|$($a.Body)|$($a.Headers['github-authentication-token-expiration'])" }`;
  const child = spawn(powershell, ["-NoProfile", "-Command", probe], { windowsHide: true });
  let output = "";
  child.stdout.setEncoding("utf8").on("data", (text) => { output += text; });
  await new Promise((resolve) => child.on("close", resolve));
  server.close();
  assert.deepEqual(output.trim().split(/\r?\n/), ["200|body 200|2027-03-01", "401|body 401|2027-03-01", "302|body 302|2027-03-01", "0||"]);
  assert.deepEqual(seen, ["/200", "/401", "/302"].map((url) => [url, "Bearer fake", "release-secrets-check"]));
});
