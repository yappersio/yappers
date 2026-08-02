import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import {
  access,
  lstat,
  mkdtemp,
  mkdir,
  readFile,
  readdir,
  realpath,
  rename,
  rm,
  unlink,
  writeFile,
} from "node:fs/promises";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";

const MIN_CLIENTS = 3;
const MAX_CLIENTS = 5;
const MAX_EVIDENCE_BYTES = 1_048_576;
const MAX_EVIDENCE_STRING_BYTES = 16_384;
const RUNTIME_MARKER = ".hub-runtime-owner";
const JOB_SUPERVISOR = path.join(path.dirname(fileURLToPath(import.meta.url)), "job-supervisor.ps1");
const FORBIDDEN_EVIDENCE_KEY =
  /(mnemonic|seed.?words?|backup.?words?|password|private.?key|secret.?key|nonce|token)/iu;
const ALLOWED_EVIDENCE_STRING_KEY =
  /^(?:action|accountId|account_id|channelId|channel_id|clientId|client_id|deviceId|device_id|digest|messageId|message_id|phase|roomId|room_id|status)$/u;
const ALLOWED_EVIDENCE_NUMBER_KEY =
  /^(?:attempt|count|durationMs|finishedAtMs|launches|revision|startedAtMs)$/u;
const ALLOWED_EVIDENCE_BOOLEAN_KEY = /^(?:complete|success)$/u;
const ALLOWED_EVIDENCE_STRING = /^[a-zA-Z0-9._:@/+\-=]{1,512}$/u;
const EVIDENCE_ENUMS = Object.freeze({
  action: new Set([
    "accept", "approve", "archive_channel", "ban_member", "bootstrap", "create",
    "create_channel", "delete_message", "deny", "edit_message", "invite", "pair",
    "pin", "react", "remove_member", "restart", "revoke_invite", "send_message",
    "sync", "update_channel",
  ]),
  phase: new Set(["offline", "online", "reconnect", "restart", "setup", "teardown"]),
  status: new Set(["converged", "denied", "failed", "passed", "pending", "ready", "synced", "unavailable"]),
});
const reservedCdpPorts = new Set();
const runtimeOwners = new WeakMap();

export async function createRuntimeRoot(prefix = "hub-desktop-runtime-") {
  assert.match(prefix, /^hub-[a-z0-9-]+-$/u, "invalid runtime root prefix");
  const runtimePath = await mkdtemp(path.join(os.tmpdir(), prefix));
  const token = randomUUID();
  await writeFile(path.join(runtimePath, RUNTIME_MARKER), token, { flag: "wx" });
  const owner = Object.freeze({ path: runtimePath, token });
  runtimeOwners.set(owner, {
    activeProcesses: new Set(),
    pendingLaunches: 0,
    phase: "active",
    tombstone: null,
  });
  return owner;
}

export async function prepareRuntimeClients(owner, clientIds) {
  const safeRoot = await assertOwnedRuntimeRoot(owner);
  assert.ok(
    Array.isArray(clientIds) &&
      clientIds.length >= MIN_CLIENTS &&
      clientIds.length <= MAX_CLIENTS,
    `runtime harness requires ${MIN_CLIENTS}-${MAX_CLIENTS} clients`,
  );
  const uniqueIds = new Set(clientIds);
  assert.equal(uniqueIds.size, clientIds.length, "runtime client ids must be unique");
  const clients = clientIds.map((clientId) => {
    assert.match(clientId, /^[a-z][a-z0-9-]{0,31}$/u, "invalid runtime client id");
    const clientRoot = path.join(safeRoot, "clients", clientId);
    return {
      clientId,
      dataDir: path.join(clientRoot, "data"),
      owner,
      webviewDir: path.join(clientRoot, "webview"),
      launches: 0,
    };
  });
  assertDistinctPaths(clients.flatMap((client) => [client.dataDir, client.webviewDir]));
  await Promise.all(
    clients.flatMap((client) => [
      mkdir(client.dataDir, { recursive: true }),
      mkdir(client.webviewDir, { recursive: true }),
    ]),
  );
  return clients;
}

export async function launchDesktopClient({
  client,
  executable,
  mailboxConfig,
  chromium,
  startupTimeoutMs = 60_000,
  extraEnv = {},
}) {
  assert.ok(client !== null && typeof client === "object", "client spec is required");
  const expectedExe = path.resolve(executable);
  const mailboxPath =
    mailboxConfig !== null && mailboxConfig !== undefined ? path.resolve(mailboxConfig) : null;
  await access(expectedExe);
  const ownerState = beginOwnerLaunch(client.owner);
  let reservation;
  let ownedProcess;
  try {
    reservation = await reserveLoopbackPort();
    const port = reservation.port;
    const env = { ...process.env, ...extraEnv };
    delete env.HUB_NETWORK_DISABLED;
    delete env.HUB_DEFAULT_MAILBOX_CONFIG;
    Object.assign(env, {
      HUB_DATA_DIR: client.dataDir,
      HUB_NETWORK_LOCAL_ONLY: "1",
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}`,
      WEBVIEW2_USER_DATA_FOLDER: client.webviewDir,
    });
    if (mailboxPath !== null) env.HUB_DEFAULT_MAILBOX_CONFIG = mailboxPath;
    await reservation.release();
    ownedProcess = await launchOwnedProcess({
      executable: expectedExe,
      argv: [],
      env,
      startupTimeoutMs,
    });
    ownerState.activeProcesses.add(ownedProcess.child);
  } catch (error) {
    const cleanupErrors = [];
    try {
      await reservation?.release();
    } catch (cleanupError) {
      cleanupErrors.push(cleanupError);
    }
    ownerState.pendingLaunches -= 1;
    if (cleanupErrors.length > 0) {
      throw new AggregateError([error, ...cleanupErrors], "desktop launch preparation cleanup failed");
    }
    throw error;
  }
  ownerState.pendingLaunches -= 1;
  const port = reservation.port;
  client.launches += 1;
  const label = `${client.clientId} launch ${client.launches}`;
  const endpoint = `http://127.0.0.1:${port}`;
  const { child, appPid } = ownedProcess;
  let browser = null;
  try {
    await waitFor(async () => {
      if (child.exitCode !== null) {
        throw new Error(`${label} exited before WebView2 initialized`);
      }
      try {
        return (await fetch(`${endpoint}/json/version`)).ok;
      } catch {
        return false;
      }
    }, startupTimeoutMs, `${label} WebView2 CDP endpoint did not start`);
    assertLoopbackPortOwnedByJob(port, ownedProcess.jobName);
    browser = await chromium.connectOverCDP(endpoint);
    const context = browser.contexts()[0];
    assert.ok(context, `${label} did not expose a WebView2 context`);
    let page = null;
    await waitFor(async () => {
      if (child.exitCode !== null) {
        throw new Error(`${label} exited while its page initialized`);
      }
      for (const candidate of context.pages()) {
        if (candidate.isClosed()) continue;
        try {
          if (
            await candidate.evaluate(
              () => typeof window.__TAURI_INTERNALS__?.invoke === "function",
            )
          ) {
            page = candidate;
            return true;
          }
        } catch {
          // WebView navigation can replace the execution context during startup.
        }
      }
      return false;
    }, startupTimeoutMs, `${label} did not expose the Tauri invoke bridge`);
    const pageErrors = [];
    page.on("pageerror", (error) => pageErrors.push(String(error)));
    return {
      browser,
      appPid,
      child,
      client,
      endpoint,
      expectedExe,
      label,
      page,
      pageErrors,
      port,
    };
  } catch (error) {
    const cleanupErrors = [];
    try {
      await browser?.close();
    } catch (cleanupError) {
      cleanupErrors.push(cleanupError);
    }
    try {
      await terminateOwnedProcess(child, label);
    } catch (cleanupError) {
      cleanupErrors.push(cleanupError);
    }
    if (child.exitCode !== null || child.signalCode !== null) {
      ownerState.activeProcesses.delete(child);
    }
    if (cleanupErrors.length > 0) {
      throw new AggregateError([error, ...cleanupErrors], `${label} startup and cleanup failed`);
    }
    throw error;
  }
}

export async function stopDesktopClient(app) {
  const failures = [];
  try {
    await app.browser?.close();
  } catch (error) {
    failures.push(error);
  }
  try {
    await terminateOwnedProcess(app.child, app.label);
  } catch (error) {
    failures.push(error);
  }
  if (app.child.exitCode !== null || app.child.signalCode !== null) {
    getOwnerState(app.client.owner).activeProcesses.delete(app.child);
  }
  if (failures.length > 0) {
    throw new AggregateError(failures, `${app.label} cleanup failed`);
  }
}

export async function launchDesktopClients({ clients, ...options }) {
  const settled = await Promise.allSettled(
    clients.map((client) => launchDesktopClient({ ...options, client })),
  );
  const apps = settled.flatMap((result) => (result.status === "fulfilled" ? [result.value] : []));
  const failures = settled.flatMap((result) =>
    result.status === "rejected" ? [result.reason] : [],
  );
  if (failures.length === 0) return apps;
  const cleanup = await Promise.allSettled(apps.map(stopDesktopClient));
  const cleanupFailures = cleanup.flatMap((result) =>
    result.status === "rejected" ? [result.reason] : [],
  );
  throw new AggregateError(
    [...failures, ...cleanupFailures],
    "desktop client batch startup failed and fulfilled launches were rolled back",
  );
}

export async function launchOwnedProcess({
  executable,
  argv = [],
  env = process.env,
  startupTimeoutMs = 10_000,
}) {
  const expectedExe = path.resolve(executable);
  await access(expectedExe);
  assert.ok(Array.isArray(argv) && argv.every((value) => typeof value === "string"));
  const encodedArguments = Buffer.from(JSON.stringify(argv), "utf8").toString("base64");
  const jobName = `HubRuntime-${randomUUID()}`;
  const child = spawn(
    "powershell.exe",
    [
      "-NoProfile",
      "-NonInteractive",
      "-ExecutionPolicy",
      "Bypass",
      "-File",
      path.resolve(JOB_SUPERVISOR),
      "-Executable",
      expectedExe,
      "-ArgumentsJsonBase64",
      encodedArguments,
      "-JobName",
      jobName,
    ],
    { env, stdio: ["ignore", "pipe", "pipe"], windowsHide: true },
  );
  try {
    const ready = await readSupervisorReady(child, startupTimeoutMs);
    assert.ok(Number.isInteger(ready.pid) && ready.pid > 0, "job supervisor returned invalid pid");
    return { appPid: ready.pid, child, jobName };
  } catch (error) {
    const cleanupErrors = [];
    if (child.exitCode === null && child.signalCode === null && !child.kill()) {
      cleanupErrors.push(new Error("job supervisor handle could not be terminated"));
    }
    try {
      await waitForExit(child, 5_000, "job supervisor did not exit after startup failure");
    } catch (cleanupError) {
      cleanupErrors.push(cleanupError);
    }
    if (cleanupErrors.length > 0) {
      throw new AggregateError([error, ...cleanupErrors], "job supervisor startup cleanup failed");
    }
    throw error;
  }
}

export async function terminateOwnedProcess(child, label) {
  if (child.exitCode !== null || child.signalCode !== null) return;
  assert.ok(Number.isInteger(child.pid) && child.pid > 0, `${label} process has no pid`);
  assert.equal(child.kill(), true, `${label} supervisor handle could not be terminated`);
  await waitForExit(child, 5_000, `${label} job supervisor did not exit`);
}

export function assertLoopbackPortOwnedByJob(port, jobName) {
  const source = [
    "using System;",
    "using System.ComponentModel;",
    "using System.Runtime.InteropServices;",
    "public static class HubJobMembership {",
    "[DllImport(\"kernel32.dll\", CharSet=CharSet.Unicode, SetLastError=true)] static extern IntPtr OpenJobObject(uint access, bool inherit, string name);",
    "[DllImport(\"kernel32.dll\", SetLastError=true)] static extern IntPtr OpenProcess(uint access, bool inherit, uint pid);",
    "[DllImport(\"kernel32.dll\", SetLastError=true)] static extern bool IsProcessInJob(IntPtr process, IntPtr job, out bool result);",
    "[DllImport(\"kernel32.dll\")] static extern bool CloseHandle(IntPtr handle);",
    "public static bool Check(string name, uint pid) { IntPtr job=OpenJobObject(4,false,name); if(job==IntPtr.Zero) throw new Win32Exception(); IntPtr process=OpenProcess(0x1000,false,pid); if(process==IntPtr.Zero){CloseHandle(job);throw new Win32Exception();} try{bool member; if(!IsProcessInJob(process,job,out member))throw new Win32Exception(); return member;} finally{CloseHandle(process);CloseHandle(job);} }",
    "}",
  ].join("\n");
  const encodedSource = Buffer.from(source, "utf8").toString("base64");
  const script = [
    `$connection = Get-NetTCPConnection -LocalAddress 127.0.0.1 -LocalPort ${port} -State Listen -ErrorAction Stop | Select-Object -First 1`,
    "if ($null -eq $connection) { throw 'CDP listener is missing' }",
    `$source = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('${encodedSource}'))`,
    "Add-Type -TypeDefinition $source -Language CSharp",
    `if (-not [HubJobMembership]::Check('${jobName}', [uint32]$connection.OwningProcess)) { throw 'CDP listener is outside the owned job' }`,
  ].join("; ");
  const result = spawnSync(
    "powershell.exe",
    ["-NoProfile", "-NonInteractive", "-Command", script],
    { encoding: "utf8", timeout: 10_000, windowsHide: true },
  );
  assert.equal(
    result.status,
    0,
    `runtime CDP listener ownership failed: ${(result.stderr || result.stdout || "").trim()}`,
  );
}

export async function writeSanitizedEvidence(file, evidence, { secretValues } = {}) {
  assert.ok(
    Array.isArray(secretValues) && secretValues.length > 0,
    "evidence secret registry is required",
  );
  const bytes = Buffer.from(`${JSON.stringify(evidence, null, 2)}\n`, "utf8");
  assert.ok(bytes.length <= MAX_EVIDENCE_BYTES, "runtime evidence exceeds byte limit");
  for (const secret of secretValues) {
    assert.equal(typeof secret, "string", "evidence secret probes must be strings");
    const needle = Buffer.from(secret, "utf8");
    assert.ok(needle.length > 0, "evidence secret probes must not be empty");
    assert.equal(bytes.includes(needle), false, "runtime evidence contains a secret probe");
  }
  validateEvidence(evidence, "evidence");
  await mkdir(path.dirname(file), { recursive: true });
  const temporary = `${file}.tmp-${process.pid}-${randomUUID()}`;
  try {
    await writeFile(temporary, bytes, { flag: "wx" });
    await rename(temporary, file);
  } finally {
    await unlink(temporary).catch((error) => {
      if (error?.code !== "ENOENT") throw error;
    });
  }
}

export async function removeRuntimeRoot(owner) {
  const state = getOwnerState(owner);
  if (state.phase === "cleanup_failed") {
    assert.notEqual(state.tombstone, null, "runtime cleanup retry lost its tombstone");
    await rm(state.tombstone, {
      recursive: true,
      force: true,
      maxRetries: 20,
      retryDelay: 100,
    });
    state.phase = "deleted";
    state.tombstone = null;
    return;
  }
  assert.equal(state.phase, "active", "runtime root is not active");
  assert.equal(state.pendingLaunches, 0, "runtime root has a pending launch");
  assert.equal(state.activeProcesses.size, 0, "runtime root still owns live processes");
  state.phase = "deleting";
  let renamed = false;
  try {
    const safeRoot = await assertOwnedRuntimeRoot(owner, "deleting");
    await assertNoReparsePoints(safeRoot);
    const tombstone = `${safeRoot}.deleting-${randomUUID()}`;
    await renameWithTransientRetry(safeRoot, tombstone);
    renamed = true;
    state.tombstone = tombstone;
    await rm(tombstone, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
    state.phase = "deleted";
    state.tombstone = null;
  } catch (error) {
    state.phase = renamed ? "cleanup_failed" : "active";
    throw error;
  }
}

async function renameWithTransientRetry(source, destination) {
  for (let attempt = 0; ; attempt += 1) {
    try {
      await rename(source, destination);
      return;
    } catch (error) {
      if (
        attempt >= 20 ||
        !["EACCES", "EBUSY", "EPERM"].includes(error?.code)
      ) {
        throw error;
      }
      await delay(100);
    }
  }
}

export async function assertBytesAbsentFromDirectory(directory, secret) {
  const needle = Buffer.from(secret, "utf8");
  assert.ok(needle.length > 0, "secret probe must not be empty");
  const pending = [path.resolve(directory)];
  while (pending.length > 0) {
    const current = pending.pop();
    for (const entry of await readdir(current, { withFileTypes: true })) {
      const candidate = path.join(current, entry.name);
      if (entry.isDirectory()) {
        pending.push(candidate);
      } else if (entry.isFile()) {
        assert.equal(
          (await readFile(candidate)).includes(needle),
          false,
          `secret probe leaked as plaintext in ${candidate}`,
        );
      }
    }
  }
}

export function assertSafeRuntimeRoot(root) {
  const resolved = path.resolve(root);
  const temp = path.resolve(os.tmpdir());
  assert.notEqual(resolved, temp, "runtime root cannot be the system temp root");
  assert.ok(
    resolved.startsWith(`${temp}${path.sep}`),
    "runtime root must be a dedicated child of the system temp directory",
  );
  assert.notEqual(path.parse(resolved).root, resolved, "runtime root cannot be a volume root");
  return resolved;
}

function getOwnerState(owner) {
  const state = runtimeOwners.get(owner);
  assert.ok(state !== undefined, "runtime owner was not created by this harness");
  return state;
}

function beginOwnerLaunch(owner) {
  const state = getOwnerState(owner);
  assert.equal(state.phase, "active", "runtime root is not accepting launches");
  state.pendingLaunches += 1;
  return state;
}

async function assertOwnedRuntimeRoot(owner, expectedPhase = "active") {
  assert.ok(owner !== null && typeof owner === "object", "runtime owner is required");
  assert.equal(getOwnerState(owner).phase, expectedPhase, `runtime root is not ${expectedPhase}`);
  assert.match(owner.token, /^[0-9a-f-]{36}$/u, "runtime owner token is invalid");
  const resolved = assertSafeRuntimeRoot(owner.path);
  const metadata = await lstat(resolved);
  assert.equal(metadata.isSymbolicLink(), false, "runtime root cannot be a symbolic link");
  const canonical = await realpath(resolved);
  assert.equal(normalizeWindowsPath(canonical), normalizeWindowsPath(resolved), "runtime root cannot be a junction");
  assert.equal(await readFile(path.join(resolved, RUNTIME_MARKER), "utf8"), owner.token, "runtime owner token mismatch");
  return resolved;
}

async function assertNoReparsePoints(root) {
  const pending = [root];
  while (pending.length > 0) {
    const current = pending.pop();
    for (const entry of await readdir(current, { withFileTypes: true })) {
      const candidate = path.join(current, entry.name);
      let metadata;
      try {
        metadata = await lstat(candidate);
      } catch (error) {
        if (error?.code === "ENOENT") continue;
        throw error;
      }
      assert.equal(metadata.isSymbolicLink(), false, `runtime root contains reparse link: ${entry.name}`);
      if (metadata.isDirectory()) pending.push(candidate);
    }
  }
}

function normalizeWindowsPath(value) {
  return path.resolve(value).toLocaleLowerCase("en-US");
}

function assertDistinctPaths(paths) {
  const normalized = paths.map(normalizeWindowsPath);
  assert.equal(new Set(normalized).size, normalized.length, "runtime paths must be distinct");
}

function validateEvidence(value, location) {
  const key = location.split(".").at(-1);
  if (value === null) {
    assert.match(key, ALLOWED_EVIDENCE_STRING_KEY, `${location} null field is not approved`);
    return;
  }
  if (typeof value === "boolean") {
    assert.match(key, ALLOWED_EVIDENCE_BOOLEAN_KEY, `${location} boolean field is not approved`);
    return;
  }
  if (typeof value === "number") {
    assert.ok(Number.isSafeInteger(value) && value >= 0, `${location} number is not bounded`);
    assert.match(key, ALLOWED_EVIDENCE_NUMBER_KEY, `${location} number field is not approved`);
    return;
  }
  if (typeof value === "string") {
    assert.ok(
      Buffer.byteLength(value, "utf8") <= MAX_EVIDENCE_STRING_BYTES,
      `${location} string exceeds byte limit`,
    );
    assert.match(key, ALLOWED_EVIDENCE_STRING_KEY, `${location} string field is not approved`);
    assert.match(value, ALLOWED_EVIDENCE_STRING, `${location} string contains unapproved bytes`);
    const enumValues = EVIDENCE_ENUMS[key];
    if (enumValues !== undefined) {
      assert.equal(enumValues.has(value), true, `${location} value is not approved`);
    }
    return;
  }
  if (Array.isArray(value)) {
    value.forEach((item, index) => validateEvidence(item, `${location}[${index}]`));
    return;
  }
  assert.ok(
    typeof value === "object" && Object.getPrototypeOf(value) === Object.prototype,
    `${location} must contain plain JSON values`,
  );
  for (const [key, item] of Object.entries(value)) {
    assert.doesNotMatch(key, FORBIDDEN_EVIDENCE_KEY, `${location}.${key} is secret-bearing`);
    validateEvidence(item, `${location}.${key}`);
  }
}

async function reserveLoopbackPort() {
  const server = net.createServer();
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const address = server.address();
  assert.ok(address !== null && typeof address === "object");
  const port = address.port;
  assert.equal(reservedCdpPorts.has(port), false, "runtime CDP port was reused");
  reservedCdpPorts.add(port);
  let released = false;
  return {
    port,
    async release() {
      if (released) return;
      released = true;
      await new Promise((resolve, reject) =>
        server.close((error) => (error ? reject(error) : resolve())),
      );
    },
  };
}

async function waitFor(predicate, timeoutMs, message) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (await predicate()) return;
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  throw new Error(message);
}

async function readSupervisorReady(child, timeoutMs) {
  let stdout = "";
  let stderr = "";
  let childError = null;
  child.stdout.setEncoding("utf8");
  child.stderr.setEncoding("utf8");
  child.stdout.on("data", (chunk) => {
    stdout += chunk;
  });
  child.stderr.on("data", (chunk) => {
    if (stderr.length < 4_096) stderr += chunk;
  });
  child.once("error", (error) => {
    childError = error;
  });
  await waitFor(() => {
    if (childError !== null) throw childError;
    const newline = stdout.indexOf("\n");
    if (newline >= 0) return true;
    if (child.exitCode !== null) {
      throw new Error(`job supervisor exited before ready: ${stderr.trim()}`);
    }
    return false;
  }, timeoutMs, "job supervisor did not become ready");
  return JSON.parse(stdout.slice(0, stdout.indexOf("\n")).trim());
}

async function waitForExit(child, timeoutMs, message) {
  if (child.exitCode !== null) return;
  await Promise.race([
    new Promise((resolve) => child.once("exit", resolve)),
    new Promise((_, reject) => setTimeout(() => reject(new Error(message)), timeoutMs)),
  ]);
}
