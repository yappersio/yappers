import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import {
  access,
  mkdir,
  mkdtemp,
  readFile,
  rm,
  writeFile,
} from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { chromium } from "playwright-core";
import { runtimeExecutable, assertRuntimeE2eExecutable } from "./runtime/runtime-feature.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..");
const repoRoot = path.resolve(desktopDir, "..", "..");
const desktopExecutable =
  process.env.HUB_DESKTOP_EXE ?? runtimeExecutable(repoRoot);
const mailboxExecutable =
  process.env.HUB_MAILBOX_EXE ??
  path.join(repoRoot, "target", "release", "hub-mailbox.exe");
const governanceMode = process.env.HUB_GOVERNANCE_RUNTIME === "1";
const artifacts = path.join(
  repoRoot,
  "target",
  governanceMode
    ? "desktop-governance-runtime-smoke"
    : "onboarding-runtime-smoke",
);
const startupTimeoutMs = 45_000;
const tempRoot = await mkdtemp(
  path.join(os.tmpdir(), "hub-onboarding-runtime-"),
);
const mailboxDataDir = path.join(tempRoot, "mailbox-data");
const mailboxConfig = path.join(tempRoot, "mailbox-client.json");
const ownerDataDir = path.join(tempRoot, "owner-data");
const joinerDataDir = path.join(tempRoot, "joiner-data");
const running = new Set();
const trace = [];
let failure = null;

assert.notEqual(
  path.resolve(ownerDataDir),
  path.resolve(joinerDataDir),
  "pairing clients must use distinct HUB_DATA_DIR values",
);
await assertRuntimeE2eExecutable(desktopExecutable);
await access(mailboxExecutable);
await rm(artifacts, { recursive: true, force: true });
await mkdir(artifacts, { recursive: true });

try {
  const mailbox = launchMailbox();
  await waitFor(
    async () => {
      try {
        await access(mailboxConfig);
        return JSON.parse(await readFile(mailboxConfig, "utf8"))
          .direct_addresses.length > 0;
      } catch {
        return false;
      }
    },
    startupTimeoutMs,
    "local mailbox client config was not created",
  );

  let owner = await startApp(ownerDataDir, "owner");
  let rootSeed = await createReadyAccount(owner.page);
  await owner.page.getByRole("link", { name: "Devices", exact: true }).click();
  const pairDeviceButton = owner.page.getByRole("button", {
    name: "Pair device",
    exact: true,
  });
  await waitFor(
    async () => !(await pairDeviceButton.isDisabled()),
    startupTimeoutMs,
    "owner account network did not become pairing-ready",
  );

  let joiner = await startApp(joinerDataDir, "joiner");
  await joiner.page
    .getByRole("button", { name: "Pair this device", exact: true })
    .click();
  await joiner.page
    .getByRole("heading", { name: "Pair this device", exact: true })
    .waitFor();
  const waitingSnapshot = await snapshot(joiner.page);
  assert.equal(waitingSnapshot.account.state, "uninitialized");
  assert.equal(waitingSnapshot.account.pairing?.state, "waiting");
  assert.ok(waitingSnapshot.account.pairing.expires_at_ms > Date.now());
  let pairingCode = waitingSnapshot.account.pairing.pairing_code;
  assert.ok(pairingCode.length > 32, "backend pairing payload is unexpectedly short");
  traceState(waitingSnapshot, "joiner");

  await pairDeviceButton.click();
  await owner.page.getByLabel("Pairing code").fill(pairingCode);
  await owner.page.getByRole("button", { name: "Pair", exact: true }).click();
  pairingCode = "";
  await waitForApproval(owner);
  await assertPairingPayloadAbsent(owner.page, waitingSnapshot);
  waitingSnapshot.account.pairing.pairing_code = "";

  const activeProgress = await waitForPairingState(
    joiner.page,
    new Set(["catching_up", "installing", "ready"]),
    startupTimeoutMs,
  );
  assert.notEqual(
    activeProgress,
    "ready",
    "pairing reached ready before runtime could prove active cancellation",
  );
  await joiner.page.getByRole("button", { name: "Cancel", exact: true }).click();
  const recoverySnapshot = await waitForAccountPairing(
    joiner.page,
    "recovery",
    startupTimeoutMs,
  );
  traceState(recoverySnapshot, "joiner");
  await joiner.page
    .getByRole("heading", { name: "Resume sync", exact: true })
    .waitFor();
  await joiner.page.screenshot({
    path: path.join(artifacts, "pairing-recovery.png"),
  });

  await joiner.browser.close();
  await forceTerminateTree(joiner.process, "joiner recovery restart");
  running.delete(joiner.process);

  joiner = await startApp(joinerDataDir, "joiner-restarted");
  const restartedRecovery = await waitForAccountPairing(
    joiner.page,
    "recovery",
    startupTimeoutMs,
  );
  traceState(restartedRecovery, "joiner-restarted");
  await joiner.page
    .getByRole("heading", { name: "Resume sync", exact: true })
    .waitFor();
  await joiner.page.screenshot({
    path: path.join(artifacts, "pairing-recovery-restarted.png"),
  });
  await joiner.page
    .getByRole("button", { name: "Retry sync", exact: true })
    .click();

  const readySnapshot = await waitForReadyAccount(
    joiner.page,
    startupTimeoutMs,
  );
  traceState(readySnapshot, "joiner-restarted");
  await joiner.page
    .getByRole("button", { name: "Enter Yappers", exact: true })
    .click();
  await joiner.page
    .getByRole("heading", { name: "Home", exact: true })
    .waitFor();
  await joiner.page.screenshot({
    path: path.join(artifacts, "pairing-ready.png"),
  });

  const ownerSnapshot = await snapshot(owner.page);
  assert.equal(ownerSnapshot.account.state, "ready");
  const pairedDevice = ownerSnapshot.account.devices.items.find(
    (device) =>
      device.deviceId === readySnapshot.account.deviceId &&
      device.deviceGeneration === readySnapshot.account.deviceGeneration,
  );
  assert.ok(
    pairedDevice,
    "approved response snapshot and joiner identity did not reconcile",
  );
  assert.equal(pairedDevice.status, "active");
  assert.equal(pairedDevice.isLocal, false);
  assert.notEqual(
    ownerSnapshot.account.deviceId,
    readySnapshot.account.deviceId,
    "pairing reused owner device identity",
  );
  const ownerNetwork = await networkCorrelation(owner.page);
  const joinerNetwork = await networkCorrelation(joiner.page);
  assert.equal(joinerNetwork.networkOwner, "full");
  assert.equal(joinerNetwork.networkFailure, null);
  assert.ok(
    joinerNetwork.lifecycle.events.some(
      (event) =>
        event.operation === "full_start" &&
        event.primaryOutcome === "completed" &&
        event.cleanupDisposition === "proven_clean" &&
        event.ownerAfter === "full",
    ),
    "A2 lifecycle correlation did not prove a clean full start",
  );

  let governance = null;
  if (governanceMode) {
    const result = await proveGovernance({
      owner,
      joiner,
      rootSeed,
      pairedDeviceId: readySnapshot.account.deviceId,
      pairedDeviceGeneration: readySnapshot.account.deviceGeneration,
    });
    owner = result.owner;
    joiner = result.joiner;
    governance = result.trace;
  }
  rootSeed = "";

  await assertNoPageErrors(owner, "owner");
  if (joiner !== null) {
    await assertNoPageErrors(joiner, "joiner");
  }
  await writeFile(
    path.join(artifacts, "pairing-trace.json"),
    `${JSON.stringify(
      {
        dataDirectoriesDistinct: true,
        states: trace,
        pairedDeviceReconciled: true,
        networkLifecycle: {
          a1: ownerNetwork,
          a2: joinerNetwork,
        },
        governance,
      },
      null,
      2,
    )}\n`,
    "utf8",
  );
  process.stdout.write(
    `${governanceMode ? "governance" : "onboarding"} runtime smoke passed; evidence: ${artifacts}\n`,
  );
} catch (error) {
  failure = error;
  throw error;
} finally {
  for (const child of running) {
    if (child.exitCode === null && child.pid !== undefined) {
      killTree(child.pid);
    }
  }
  await new Promise((resolve) => setTimeout(resolve, 500));
  try {
    await rm(tempRoot, {
      recursive: true,
      force: true,
      maxRetries: 20,
      retryDelay: 100,
    });
  } catch (error) {
    if (failure === null) throw error;
  }
}

async function createReadyAccount(page) {
  // Current onboarding (the same anatomy spaces-runtime-smoke.mjs drives): experience and
  // privacy, create, skip the optional password, the backup words shown and three checked,
  // the profile, then ready.
  const card = (step) =>
    page.locator(`[data-scope="onboarding-card"][data-step="${step}"]:not([inert])`);
  const primary = (step) =>
    card(step).locator('[data-part="actions"] button[data-variant="primary"]');
  for (const step of ["experience", "connection-privacy"]) {
    await card(step).waitFor();
    await primary(step).click();
  }
  await card("account").locator('[data-scope="onboarding"][data-kind="create"] button').click();
  await card("password").locator('[data-part="actions"] button:not([type="submit"])').click();
  const wordNodes = card("backup").locator('[data-scope="onboarding"][data-part="word"]');
  await wordNodes.first().waitFor();
  const seedWords = await wordNodes.allTextContents();
  assert.ok(seedWords.length >= 12, "backend did not return account mnemonic");
  const rootSeed = seedWords.join(" ");
  const backup = await page.evaluate(() =>
    window.__TAURI_INTERNALS__.invoke("resume_account_backup"),
  );
  backup.backupWords = "";
  await primary("backup").click();
  const inputs = card("backup").locator('[data-part="verify-grid"] input');
  await inputs.first().waitFor();
  for (let index = 0; index < (await inputs.count()); index += 1) {
    await inputs.nth(index).fill(seedWords[backup.verificationPositions[index]]);
  }
  await primary("backup").click();
  seedWords.fill("");
  // The display name is required: onboarding never ends without one.
  await card("profile").locator('input[autocomplete="name"]').fill("Onboarding");
  await primary("profile").click();
  await primary("ready").click();
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  return rootSeed;
}

async function proveGovernance({
  owner,
  joiner,
  rootSeed,
  pairedDeviceId,
  pairedDeviceGeneration,
}) {
  await joiner.page.getByRole("link", { name: "Devices", exact: true }).click();
  const beforeAdmin = await snapshot(joiner.page);
  assert.equal(beforeAdmin.account.state, "ready");
  assert.equal(beforeAdmin.account.isAdmin, false);
  await joiner.page
    .getByRole("button", { name: "Enable administration", exact: true })
    .click();
  const seedInput = joiner.page.getByLabel("Seed words", { exact: true });
  await seedInput.fill(rootSeed);
  const submittedSeed = rootSeed;
  rootSeed = "";
  await joiner.page
    .getByRole("button", { name: "Enable administration", exact: true })
    .last()
    .click();
  await joiner.page
    .getByRole("button", { name: "Pair device", exact: true })
    .waitFor({ timeout: startupTimeoutMs });
  const afterAdmin = await snapshot(joiner.page);
  assert.equal(afterAdmin.account.state, "ready");
  assert.equal(afterAdmin.account.isAdmin, true);
  await assertSecretValueAbsent(joiner.page, submittedSeed, "admin seed");
  await joiner.page.screenshot({
    path: path.join(artifacts, "governance-admin-import.png"),
  });

  await owner.page.getByRole("link", { name: "Devices", exact: true }).click();
  const remoteRow = owner.page.locator(
    `.device-ledger-list button[data-focus-target="device:${pairedDeviceId}:${pairedDeviceGeneration}"]`,
  );
  await remoteRow.focus();
  await owner.page.keyboard.press("Enter");
  await owner.page
    .getByRole("button", { name: "Revoke device", exact: true })
    .click();
  // The device panel asks through the shared confirmation, an alert dialog named by its question.
  const revokeDialog = owner.page.getByRole("alertdialog", {
    name: `Revoke Device ${pairedDeviceId.slice(0, 7)}?`,
    exact: true,
  });
  await revokeDialog.waitFor();
  await revokeDialog
    .getByRole("button", { name: "Revoke device", exact: true })
    .click();
  await owner.page
    .getByText("Device revoked", { exact: true })
    .waitFor({ timeout: startupTimeoutMs });
  await owner.page.screenshot({
    path: path.join(artifacts, "governance-revoke-committed.png"),
  });

  await assertNoPageErrors(joiner, "joiner");
  await joiner.browser.close();
  await forceTerminateTree(joiner.process, "revoked joiner shutdown");
  running.delete(joiner.process);

  await owner.browser.close();
  await forceTerminateTree(owner.process, "owner governance restart");
  running.delete(owner.process);
  const restartedOwner = await startApp(ownerDataDir, "owner-restarted");
  const restartedSnapshot = await waitForReadyAccount(
    restartedOwner.page,
    startupTimeoutMs,
  );
  const revoked = restartedSnapshot.account.devices.items.find(
    (device) =>
      device.deviceId === pairedDeviceId &&
      device.deviceGeneration === pairedDeviceGeneration,
  );
  assert.ok(revoked, "revoked device generation disappeared after restart");
  assert.equal(revoked.status, "revoked");
  await restartedOwner.page
    .getByRole("link", { name: "Devices", exact: true })
    .click();
  await restartedOwner.page
    .locator('.device-ledger .device-state-cue[data-device-state="revoked"]')
    .waitFor();
  await restartedOwner.page.screenshot({
    path: path.join(artifacts, "governance-revoke-restart.png"),
  });

  return {
    owner: restartedOwner,
    joiner: null,
    trace: {
      adminImportedOnPairedDevice: true,
      revokedDeviceId: pairedDeviceId,
      revokedDeviceGeneration: pairedDeviceGeneration,
      statusAfterOwnerRestart: revoked.status,
    },
  };
}

async function assertSecretValueAbsent(page, secret, label) {
  const surfaces = await page.evaluate(() => [
    document.body?.innerText ?? "",
    ...Array.from(
      document.querySelectorAll("input, textarea"),
      (element) => element.value,
    ),
    ...Array.from(
      { length: localStorage.length },
      (_, index) => localStorage.getItem(localStorage.key(index)) ?? "",
    ),
    ...Array.from(
      { length: sessionStorage.length },
      (_, index) => sessionStorage.getItem(sessionStorage.key(index)) ?? "",
    ),
  ]);
  assert.equal(
    surfaces.some((surface) => surface.includes(secret)),
    false,
    `${label} remained in DOM or web storage`,
  );
}

function launchMailbox() {
  const child = spawn(
    mailboxExecutable,
    [
      "--local-only",
      "--data-dir",
      mailboxDataDir,
      "--health-bind",
      "127.0.0.1:0",
      "--write-client-config",
      mailboxConfig,
    ],
    { stdio: "ignore", windowsHide: true },
  );
  running.add(child);
  return child;
}

async function startApp(dataDir, label) {
  const port = reservePortSync();
  const env = { ...process.env };
  delete env.HUB_NETWORK_DISABLED;
  Object.assign(env, {
    HUB_DATA_DIR: dataDir,
    HUB_DEFAULT_MAILBOX_CONFIG: mailboxConfig,
    HUB_NETWORK_LOCAL_ONLY: "1",
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port} --lang=en-US`,
    WEBVIEW2_USER_DATA_FOLDER: path.join(tempRoot, `webview-${label}`),
  });
  const child = spawn(desktopExecutable, [], {
    env,
    stdio: ["ignore", "ignore", "ignore"],
    windowsHide: false,
  });
  running.add(child);
  const endpoint = `http://127.0.0.1:${port}`;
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
  const browser = await chromium.connectOverCDP(endpoint);
  const context = browser.contexts()[0];
  assert.ok(context, `${label} did not expose a WebView2 context`);
  let page = null;
  await waitFor(
    async () => {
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
          // Candidate is still navigating or was replaced.
        }
      }
      return false;
    },
    startupTimeoutMs,
    `${label} did not expose a ready Tauri page`,
  );
  assert.ok(page, `${label} ready page selection failed`);
  const pageErrors = [];
  page.on("pageerror", (error) => pageErrors.push(error.message));
  page.on("console", (message) => {
    if (message.type() === "error") {
      const location = message.location();
      if (
        message.text().includes("404 (Not Found)") &&
        location.url.endsWith("/favicon.ico")
      ) {
        return;
      }
      pageErrors.push(`console: ${message.text()}`);
    }
  });
  await page.waitForLoadState("domcontentloaded");
  return {
    process: child,
    browser,
    page,
    pageErrors,
  };
}

async function waitForPairingState(page, accepted, timeoutMs) {
  let observed = null;
  await waitFor(async () => {
    const current = await snapshot(page);
    const state =
      current.account.state === "ready"
        ? "ready"
        : current.account.pairing?.state;
    if (state) traceState(current, "joiner");
    if (state && accepted.has(state)) {
      observed = state;
      return true;
    }
    return false;
  }, timeoutMs, `pairing did not reach ${[...accepted].join("/")}`);
  return observed;
}

async function waitForApproval(app) {
  const { page } = app;
  const approved = page.getByText("Device authorization started", {
    exact: true,
  });
  const error = page.locator("#pair-device-error");
  await waitFor(
    async () => (await approved.count()) > 0 || (await error.count()) > 0,
    startupTimeoutMs,
    "pairing approval produced neither result nor typed failure",
  );
  if ((await error.count()) > 0) {
    throw new Error(`pairing approval failed: ${await error.innerText()}`);
  }
  await page
    .locator(".device-governance-result")
    .getByRole("button", { name: "Close", exact: true })
    .click();
}

async function waitForAccountPairing(page, state, timeoutMs) {
  let result = null;
  let lastObserved = "unknown";
  try {
    await waitFor(async () => {
      const current = await snapshot(page);
      lastObserved =
        current.account.state === "uninitialized"
          ? current.account.pairing?.state ?? "entry"
          : current.account.state;
      if (
        current.account.state === "uninitialized" &&
        current.account.pairing?.state === state
      ) {
        result = current;
        return true;
      }
      return false;
    }, timeoutMs, `pairing did not reach ${state}`);
  } catch (error) {
    throw new Error(
      `pairing did not reach ${state}; last state: ${lastObserved}`,
      { cause: error },
    );
  }
  return result;
}

async function waitForReadyAccount(page, timeoutMs) {
  let result = null;
  await waitFor(async () => {
    const current = await snapshot(page);
    if (current.account.state === "ready") {
      result = current;
      return true;
    }
    traceState(current, "joiner-restarted");
    return false;
  }, timeoutMs, "paired joiner did not become ready");
  return result;
}

function traceState(current, client) {
  const state =
    current.account.state === "uninitialized"
      ? current.account.pairing?.state ?? "entry"
      : current.account.state;
  if (
    trace.at(-1)?.client !== client ||
    trace.at(-1)?.state !== state
  ) {
    trace.push({ client, revision: current.revision, state });
  }
}

async function snapshot(page) {
  for (let attempt = 0; attempt < 20; attempt += 1) {
    try {
      const result = await page.evaluate(async () => {
        try {
          return {
            ok: true,
            value: await window.__TAURI_INTERNALS__.invoke("get_app_snapshot"),
          };
        } catch (error) {
          return { ok: false, error };
        }
      });
      if (!result.ok) {
        if (
          result.error?.name === "TypeError" &&
          attempt < 19 &&
          !page.isClosed()
        ) {
          await page.waitForTimeout(50);
          continue;
        }
        throw new Error(
          `snapshot invoke failed: ${JSON.stringify(result.error)}`,
        );
      }
      return result.value;
    } catch (error) {
      const transientNavigation =
        !page.isClosed() &&
        /Execution context was destroyed|Cannot find context|frame was detached/iu.test(
          String(error),
        );
      if (!transientNavigation || attempt === 19) throw error;
      await page.waitForTimeout(50);
    }
  }
  throw new Error("snapshot retry budget exhausted");
}

async function networkCorrelation(page) {
  const diagnostic = await page.evaluate(async () =>
    window.__TAURI_INTERNALS__.invoke("get_network_diagnostic"),
  );
  return {
    networkState: diagnostic.networkState,
    networkFailure: diagnostic.networkFailure,
    networkOwner: diagnostic.networkOwner,
    lifecycle: diagnostic.lifecycle,
  };
}

async function assertPairingPayloadAbsent(page, waitingSnapshot) {
  const payload = waitingSnapshot.account.pairing.pairing_code;
  const surfaces = await page.evaluate(() => [
    document.body?.innerText ?? "",
    ...Array.from(
      document.querySelectorAll("input, textarea"),
      (element) => element.value,
    ),
    ...Array.from(
      { length: localStorage.length },
      (_, index) => localStorage.getItem(localStorage.key(index)) ?? "",
    ),
    ...Array.from(
      { length: sessionStorage.length },
      (_, index) => sessionStorage.getItem(sessionStorage.key(index)) ?? "",
    ),
  ]);
  assert.equal(
    surfaces.some((surface) => surface.includes(payload)),
    false,
    "pairing payload remained in approver DOM or web storage",
  );
}

async function assertNoPageErrors(app, label) {
  await app.page.waitForTimeout(250);
  assert.deepEqual(app.pageErrors, [], `${label} runtime emitted a page error`);
}

function reservePortSync() {
  const script = [
    "$listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)",
    "$listener.Start()",
    "$port = ([System.Net.IPEndPoint]$listener.LocalEndpoint).Port",
    "$listener.Stop()",
    "Write-Output $port",
  ].join("; ");
  const result = spawnSync(
    "powershell.exe",
    ["-NoProfile", "-Command", script],
    { encoding: "utf8" },
  );
  assert.equal(result.status, 0, "failed to reserve a CDP port");
  const port = Number.parseInt(result.stdout.trim(), 10);
  assert.ok(Number.isInteger(port) && port > 0);
  return port;
}

function killTree(pid) {
  spawnSync("taskkill.exe", ["/PID", String(pid), "/T", "/F"], {
    stdio: "ignore",
  });
}

async function forceTerminateTree(child, label) {
  if (child.exitCode !== null) return;
  assert.ok(child.pid !== undefined, `${label} process has no pid`);
  killTree(child.pid);
  await waitFor(
    () => child.exitCode !== null,
    5_000,
    `${label} did not exit after taskkill`,
  );
}

async function waitFor(predicate, timeoutMs, message) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (await predicate()) return;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error(message);
}
