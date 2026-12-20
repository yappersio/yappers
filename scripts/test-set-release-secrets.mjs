// node --test scripts/test-set-release-secrets.mjs   (Windows PowerShell only)
// Runs set-release-secrets.ps1 against a stand-in `gh` with a made-up GitHub behind it and made-up
// values.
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

const OWNER = { login: "executionreverted", id: 4711 };
const REPO = "executionreverted/the-web";

/** The stand-in: answers the calls the script makes from `state`, like GitHub's REST API does. */
const FAKE_GH = String.raw`
import fs from "node:fs";
const [stateFile, logFile] = [process.env.FAKE_STATE, process.env.FAKE_LOG];
const state = JSON.parse(fs.readFileSync(stateFile, "utf8"));
const args = process.argv.slice(2), input = fs.readFileSync(0);
fs.appendFileSync(logFile, JSON.stringify({ call: args.join(" "), input: input.toString("base64") }) + "\n");
// Like a wrapper that repeats what it was given.
console.error("err " + input);
const end = (code, output) => { if (output !== undefined) console.log(output); fs.writeFileSync(stateFile, JSON.stringify(state)); process.exit(code); };
const refuse = (status, message) => end(1, JSON.stringify({ message, status: String(status) }));
const flag = (name) => args.includes(name) ? args[args.indexOf(name) + 1] : undefined;
if (args[0] === "secret") {
  const store = flag("--env") ? state.environmentSecrets : state.repositorySecrets;
  if (flag("--env") && !state.environment) end(1);
  if (args[1] === "list") end(state.listExit ?? 0, JSON.stringify(store.map((name) => ({ name }))));
  if (args[1] === "set") { if (state.setExit) { console.log("out " + input); end(state.setExit); } if (!store.includes(args[2])) store.push(args[2]); end(0, "out " + input); }
  if (args[1] === "delete") { const at = store.indexOf(args[2]); if (at < 0) end(1); store.splice(at, 1); end(0); }
}
const method = flag("--method") ?? "GET", path = args.at(-1) === "-" ? args.at(-3) : args.at(-1);
const body = input.length ? JSON.parse(input) : undefined;
const base = "repos/${REPO}", environment = base + "/environments/release", policies = environment + "/deployment-branch-policies";
const show = (value) => end(0, JSON.stringify(value));
if (path === "user") show(state.user);
if (path === base) show({ private: state.private, owner: ${JSON.stringify(OWNER)} });
if (path === environment && method === "GET") state.environment ? show(state.environment) : refuse(404, "Not Found");
if (path === environment && method === "DELETE") { state.environment = null; end(0); }
if (path === environment && method === "PUT") {
  const rules = body.reviewers.map(({ type, id }) => ({ type, reviewer: { id, login: id === ${OWNER.id} ? "${OWNER.login}" : "other" } }));
  const bare = { name: "release", protection_rules: [], deployment_branch_policy: null };
  if (state.reviewers === "refused") { if (state.leavesBare) state.environment ??= bare; refuse(422, "Failed to create the environment protection rule. Please ensure the billing plan supports the required reviewers protection rule."); }
  if (state.reviewers === "server error") refuse(500, "Server Error");
  state.environment = { ...bare, deployment_branch_policy: body.deployment_branch_policy,
    protection_rules: state.reviewers === "dropped" ? [] : [{ type: "required_reviewers", prevent_self_review: body.prevent_self_review, reviewers: rules }] };
  show(state.environment);
}
if (path.split("?")[0] === policies && method === "GET") show({ total_count: state.policies.length, branch_policies: state.policies });
if (path === policies && method === "POST") { if (state.policyExit) refuse(404, "Not Found"); state.policies.push({ id: 900, ...body }); show(state.policies.at(-1)); }
if (path.startsWith(policies + "/") && method === "DELETE") { state.policies = state.policies.filter(({ id }) => String(id) !== path.split("/").at(-1)); end(0); }
refuse(418, "the stand-in does not know " + args.join(" "));
`;

const FRESH = {
  user: { ...OWNER, plan: { name: "enterprise" } }, private: true, reviewers: "kept",
  environment: null, policies: [], environmentSecrets: [], repositorySecrets: [],
};
const protectedEnvironment = (changes = {}) => ({
  name: "release", deployment_branch_policy: { protected_branches: false, custom_branch_policies: true },
  protection_rules: [{ type: "required_reviewers", prevent_self_review: false, reviewers: [{ type: "User", reviewer: OWNER }] }],
  ...changes,
});
const MASTER = { id: 1, name: "master", type: "branch" };

/** Runs the script over `files` (or with `-Check`) against a GitHub in `state`. */
function run(files, changes = {}) {
  const root = mkdtempSync(path.join(os.tmpdir(), "release-secrets-"));
  try {
    const [bin, folder, log, state] = ["bin", "folder", "calls.txt", "state.json"].map((name) => path.join(root, name));
    mkdirSync(bin);
    mkdirSync(folder);
    writeFileSync(log, "");
    writeFileSync(state, JSON.stringify({ ...FRESH, ...changes }));
    writeFileSync(path.join(bin, "gh.mjs"), FAKE_GH);
    writeFileSync(path.join(bin, "gh.cmd"), `@"${process.execPath}" "%~dp0gh.mjs" %*\r\n`);
    for (const [name, content] of Object.entries(files ?? {})) writeFileSync(path.join(folder, name), content);
    const env = { ...standInEnvironment(root, bin), FAKE_STATE: state, FAKE_LOG: log };
    const result = spawnSync("powershell.exe",
      ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", script, ...(files ? ["-From", folder] : ["-Check"])],
      { encoding: "utf8", windowsHide: true, env });
    const output = result.stdout + result.stderr;
    const calls = readFileSync(log, "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line));
    for (const { call } of calls) {
      // A collaborator's workflow can read a repository secret: none is ever set, whatever happens.
      if (call.startsWith("secret set")) assert.match(call, / --env release( |$)/, "a secret went to the repository");
    }
    assert.doesNotMatch(output, new RegExp(SENTINEL), "a value was printed");
    assert.doesNotMatch(output, /CategoryInfo|FullyQualifiedErrorId/, `the script crashed: ${output}`);
    return { status: result.status, output, calls, state: JSON.parse(readFileSync(state, "utf8")) };
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}
const token = { "RELEASES_TOKEN.txt": SENTINEL };
const changing = (calls) => calls.map(({ call }) => call).filter((call) => /^secret (set|delete)|--method (PUT|POST|DELETE)/.test(call));

const p8 = "-----BEGIN PRIVATE KEY-----\nMADEUPMADEUPMADEUPMADEUPMADEUPMADEUPMADEUP\n-----END PRIVATE KEY-----\n";

test("the protected environment comes first, then each value over stdin, then the old token goes", { skip }, () => {
  const { status, output, calls, state } = run(
    { "RELEASES_TOKEN.txt": `\ufeff  ${SENTINEL} \r\n`, "ANDROID_KEY_ALIAS.txt": "made-up", "APPLE_ID.txt": "REPLACE_ME with it\n" },
    { repositorySecrets: ["RELEASES_TOKEN", "UNRELATED"] });
  assert.equal(status, 0, output);
  assert.deepEqual(changing(calls), [
    `api --method PUT repos/${REPO}/environments/release --input -`,
    `api --method POST repos/${REPO}/environments/release/deployment-branch-policies --input -`,
    `secret set ANDROID_KEY_ALIAS --env release -R ${REPO}`,
    `secret set RELEASES_TOKEN --env release -R ${REPO}`,
    `secret delete RELEASES_TOKEN -R ${REPO}`,
  ]);
  const sent = (start) => Buffer.from(calls.find(({ call }) => call.startsWith(start)).input, "base64").toString();
  assert.deepEqual(JSON.parse(sent("api --method PUT")), {
    wait_timer: 0, prevent_self_review: false, reviewers: [{ type: "User", id: OWNER.id }],
    deployment_branch_policy: { protected_branches: false, custom_branch_policies: true },
  });
  assert.deepEqual(JSON.parse(sent("api --method POST")), { name: "master", type: "branch" });
  assert.equal(sent("secret set RELEASES_TOKEN"), SENTINEL);
  assert.deepEqual(state.environmentSecrets, ["ANDROID_KEY_ALIAS", "RELEASES_TOKEN"]);
  assert.deepEqual(state.repositorySecrets, ["UNRELATED"]);
  assert.match(output, /set {6}RELEASES_TOKEN/);
  assert.match(output, /skipped {2}APPLE_ID/);
  assert.match(output, /deleted {2}RELEASES_TOKEN/);
});

test("a free plan on a private repository changes nothing", { skip }, () => {
  const { status, output, calls } = run(token, { user: { ...OWNER, plan: { name: "free" } }, repositorySecrets: ["RELEASES_TOKEN"] });
  assert.equal(status, 1);
  assert.equal(output.trim(), "Environments need GitHub Pro for a private repo; nothing was changed");
  assert.deepEqual(changing(calls), []);
  // A public repository has environments on every plan.
  assert.equal(run(token, { user: { ...OWNER, plan: { name: "free" } }, private: false }).status, 0);
});

test("a plan without required reviewers ends with nothing changed, refused or silently dropped", { skip }, () => {
  const before = { user: { ...OWNER, plan: { name: "pro" } }, repositorySecrets: ["RELEASES_TOKEN"] };
  for (const changes of [{ reviewers: "refused" }, { reviewers: "refused", leavesBare: true }, { reviewers: "dropped" },
    { reviewers: "refused", user: OWNER }]) { // the plan is not always in the answer
    const { status, output, state } = run(token, { ...before, ...changes });
    assert.equal(status, 1, output);
    assert.equal(output.trim(), "Required reviewers in a private repo need GitHub Enterprise, GitHub Pro is not enough; nothing was changed");
    assert.equal(state.environment, null, "the environment this run made is gone again");
    assert.deepEqual([state.environmentSecrets, state.repositorySecrets], [[], ["RELEASES_TOKEN"]]);
  }
});

test("an environment that was there before is kept when GitHub refuses the rules", { skip }, () => {
  const existing = { environment: protectedEnvironment({ protection_rules: [] }), environmentSecrets: ["APPLE_ID"] };
  const { status, output, state } = run(token, { ...existing, reviewers: "refused" });
  assert.equal(status, 1);
  assert.match(output, /GitHub Enterprise.*; no secret was set/);
  assert.deepEqual([state.environment, state.environmentSecrets], [existing.environment, ["APPLE_ID"]]);
});

test("any other refusal stops before the first secret", { skip }, () => {
  for (const [changes, expected] of [
    [{ reviewers: "server error" }, /HTTP 500.*nothing was changed/],
    [{ policyExit: true }, /only master.*HTTP 404.*nothing was changed/],
    [{ user: { login: "picoSols", id: 1, plan: { name: "pro" } } }, /^Run this as executionreverted.*nothing was changed/],
  ]) {
    const { status, output, state } = run(token, changes);
    assert.equal(status, 1, output);
    assert.match(output.trim(), expected);
    assert.deepEqual([state.environment, state.environmentSecrets], [null, []]);
  }
});

test("a looser environment is tightened to the owner and master", { skip }, () => {
  const { status, output, calls, state } = run(token, {
    environment: protectedEnvironment({ protection_rules: [{ type: "required_reviewers", prevent_self_review: true,
      reviewers: [{ type: "User", reviewer: { login: "other", id: 5 } }] }] }),
    policies: [{ id: 7, name: "*", type: "branch" }, { ...MASTER, type: "tag", id: 8 }, MASTER],
  });
  assert.equal(status, 0, output);
  assert.deepEqual(state.policies, [MASTER]);
  assert.deepEqual(state.environment, protectedEnvironment());
  assert.ok(!changing(calls).some((call) => call.includes("--method POST")), "master is not added twice");
});

test("a failing gh cannot put the value on the screen", { skip }, () => {
  const { status, output, state } = run(token, { setExit: 4, repositorySecrets: ["RELEASES_TOKEN"] });
  assert.equal(status, 1);
  assert.match(output, /RELEASES_TOKEN.*exit code 4/);
  assert.deepEqual(state.repositorySecrets, ["RELEASES_TOKEN"], "the old one stays until the new one is set");
});

test("a refused file names the secret, never the file, and gh is not called", { skip }, () => {
  for (const files of [
    { "AuthKey_ABCDE12345.p8": p8, "AuthKey_FGHIJ67890.p8": p8 }, // Apple puts the key ID in the name
    { [`${SENTINEL}.p12`]: "not a certificate".repeat(9) },
    { "APPLE_API_KEY_ID.txt": `${SENTINEL}\nsecond line` },
    { "RELEASES_TOKEN.txt": " \n" },
    { "updater.key": SENTINEL },
  ]) {
    const { status, output, calls } = run(files);
    assert.equal(status, 1, output);
    assert.deepEqual(calls, []);
    assert.match(output, /^(APPLE|TAURI|RELEASES)_[A-Z0-9_]+: /m);
    assert.doesNotMatch(output, /AuthKey|ABCDE12345|FGHIJ67890|updater\.key|\.p12/);
  }
});

test("-Check shows the rules and the names, and is ready only when both are right", { skip }, () => {
  const all = ["APPLE_CERTIFICATE", "APPLE_CERTIFICATE_PASSWORD", "APPLE_PROVISIONING_PROFILE", "TAURI_SIGNING_PRIVATE_KEY",
    "TAURI_SIGNING_PRIVATE_KEY_PASSWORD", "ANDROID_KEYSTORE", "ANDROID_KEYSTORE_PASSWORD", "ANDROID_KEY_ALIAS",
    "ANDROID_KEY_PASSWORD", "GOOGLE_SERVICES_JSON", "RELEASES_TOKEN", "APPLE_ID", "APPLE_APP_PASSWORD"];
  const ready = { environment: protectedEnvironment(), policies: [MASTER], environmentSecrets: all };
  const good = run(null, ready);
  assert.equal(good.status, 0, good.output);
  assert.match(good.output, /reviewer {2}executionreverted/);
  assert.match(good.output, /branch {4}master/);
  assert.match(good.output, /present {2}RELEASES_TOKEN/);
  assert.match(good.output, /^Ready/m);
  assert.deepEqual(changing(good.calls), [], "-Check changes nothing");
  for (const [changes, expected] of [
    [{ environment: null }, /no environment named release/],
    [{ environment: protectedEnvironment({ protection_rules: [] }) }, /the owner is not its only reviewer/],
    [{ environment: protectedEnvironment({ deployment_branch_policy: null }), policies: [] }, /more than master may use it/],
    [{ policies: [MASTER, { id: 2, name: "*", type: "branch" }] }, /more than master may use it/],
    [{ environmentSecrets: all.filter((name) => name !== "RELEASES_TOKEN"), repositorySecrets: ["RELEASES_TOKEN"] }, /missing {2}RELEASES_TOKEN/],
    [{ repositorySecrets: ["APPLE_ID"] }, /APPLE_ID is also a repository secret/],
    [{ environmentSecrets: all.filter((name) => name !== "APPLE_ID") }, /^Not ready/m],
    [{ listExit: 4 }, /exit code 4/],
  ]) {
    const { status, output } = run(null, { ...ready, ...changes });
    assert.equal(status, 1, output);
    assert.match(output, expected);
  }
});
