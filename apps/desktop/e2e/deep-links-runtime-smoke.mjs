import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { access, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { chromium } from "playwright-core";
import {
  runtimeExecutable, assertRuntimeE2eExecutable, assertRuntimeE2ePayload,
} from "./runtime/runtime-feature.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..");
const repoRoot = path.resolve(desktopDir, "..", "..");
const targetRoot = path.join(repoRoot, "target");
const executable = process.env.HUB_DESKTOP_EXE ?? runtimeExecutable(repoRoot);
assert.equal(process.platform, "win32", "installed deep-link smoke requires Windows");
const args = new Set(process.argv.slice(2));
assert.ok(
  args.size === process.argv.length - 2 &&
    [...args].every((arg) => arg === "--foreground" || arg === "--build"),
  "usage: --foreground [--build]",
);
// A deep link must bring the window to the front, so this smoke takes the owner's focus.
assert.ok(args.has("--foreground"), "deep-links takes the owner's focus: pass --foreground");
// A release and NSIS build is heavy on a shared machine, so it runs only when asked.
if (args.has("--build")) {
  assert.ok(!process.env.HUB_DEEP_LINK_INSTALLER, "--build replaces HUB_DEEP_LINK_INSTALLER");
  const builder = path.join(here, "runtime/build-runtime-e2e.mjs");
  const build = spawnSync(process.execPath, [builder, "--nsis"], {
    stdio: "inherit",
    windowsHide: true,
  });
  assert.equal(build.status, 0, "unsigned runtime-e2e NSIS build failed");
}
await assertRuntimeE2eExecutable(executable);
const config = JSON.parse(
  await readFile(path.join(desktopDir, "src-tauri/tauri.conf.json"), "utf8"),
);
const installer =
  process.env.HUB_DEEP_LINK_INSTALLER ??
  path.join(
    path.dirname(runtimeExecutable(repoRoot)),
    "bundle",
    "nsis",
    `Yappers_${config.version}_${process.arch}-setup.exe`,
  );
const artifacts = path.join(targetRoot, "desktop-deep-links-runtime-smoke");
const installRoot = path.join(targetRoot, "deep-links-installed");
const installDir = path.join(installRoot, "app");
const installedExe = path.join(installDir, "yappers.exe");
const uninstaller = path.join(installDir, "uninstall.exe");
const startupTimeoutMs = 30_000;
const runningPids = new Set();

assertChildPath(targetRoot, installRoot);
assertChildPath(targetRoot, artifacts);
await access(installer);
await assertNoExistingHubInstall();
await assertNoHubProcesses();
await rm(installRoot, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
await rm(artifacts, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
await mkdir(installRoot, { recursive: true });
await mkdir(artifacts, { recursive: true });
const runtimeRoot = await mkdtemp(path.join(installRoot, "runtime-"));
const dataDir = path.join(runtimeRoot, "data");
let browser = null;
let primaryPid = null;
let failure = null;

try {
  install();
  await access(installedExe);
  await assertRuntimeE2ePayload(installedExe, executable);
  await access(uninstaller);
  const registry = assertExactProtocolRegistration();

  const prepared = await launchDirect("prepare");
  browser = prepared.browser;
  await prepareReadyAccount(prepared.page);
  await assertNoPageErrors(prepared, "prepared account");
  await browser.close();
  browser = null;
  await terminatePid(prepared.pid, "prepared account");

  const coldPort = reservePortSync();
  activateUrl("yappers://devices", activationEnvironment(coldPort, "cold"));
  primaryPid = await waitForSingleInstalledProcess();
  runningPids.add(primaryPid);
  const cold = await attachToPort(coldPort, "cold deep link");
  browser = cold.browser;
  await cold.page.getByRole("heading", { name: "Devices", exact: true }).waitFor();
  await assertFocused(cold.page, "cold deep link");
  await cold.page.screenshot({
    path: path.join(artifacts, "cold-start-devices.png"),
    fullPage: true,
  });

  activateUrl("yappers://activity", activationEnvironment(coldPort, "running"));
  await cold.page
    .getByRole("heading", { name: "All network activity", exact: true })
    .waitFor();
  await waitForSingleInstalledProcess();
  await assertFocused(cold.page, "running deep link");
  await cold.page.screenshot({
    path: path.join(artifacts, "running-activity.png"),
    fullPage: true,
  });

  await closeMainWindow(cold.page);
  await waitFor(
    async () => !(await isMainWindowVisible(cold.page)),
    5_000,
    "main window did not hide before deep-link activation",
  );
  assert.equal(await installedProcessCount(), 1, "hidden app process exited");
  await cold.page.waitForTimeout(2_100);
  activateUrl("yappers://devices", activationEnvironment(coldPort, "hidden"));
  await waitFor(
    () => isMainWindowVisible(cold.page),
    5_000,
    "deep link did not restore hidden main window",
  );
  await cold.page.getByRole("heading", { name: "Devices", exact: true }).waitFor();
  await assertFocused(cold.page, "hidden deep link");
  await cold.page.screenshot({
    path: path.join(artifacts, "hidden-restored-devices.png"),
    fullPage: true,
  });

  const headingTrace = await startHeadingTrace(cold.page);
  for (let index = 0; index < 12; index += 1) {
    activateUrl("yappers://activity", activationEnvironment(coldPort, `rapid-${index}`));
  }
  await cold.page
    .getByRole("heading", { name: "All network activity", exact: true })
    .waitFor();
  await waitFor(
    async () => (await installedProcessCount()) === 1,
    10_000,
    "rapid activations left a second product process",
  );
  const rapidHeadings = await stopHeadingTrace(cold.page, headingTrace);
  assert.ok(
    rapidHeadings.filter((heading) => heading === "All network activity").length <= 1,
    "rapid duplicate activations produced repeated trusted route transitions",
  );
  await cold.page.screenshot({
    path: path.join(artifacts, "rapid-activation-deduped.png"),
    fullPage: true,
  });

  const trustedHeadingBeforeInvalid = await primaryHeading(cold.page);
  activateUrl(
    "yappers://unknown?token=private",
    activationEnvironment(coldPort, "invalid"),
  );
  await cold.page.waitForTimeout(500);
  assert.equal(
    await primaryHeading(cold.page),
    trustedHeadingBeforeInvalid,
    "invalid URL changed trusted route",
  );
  const trustedSurfaces = await cold.page.evaluate(() => [
    document.body?.innerText ?? "",
    document.documentElement?.outerHTML ?? "",
    localStorage.length === 0 ? "" : JSON.stringify(localStorage),
    sessionStorage.length === 0 ? "" : JSON.stringify(sessionStorage),
  ]);
  assert.equal(
    trustedSurfaces.some((surface) => surface.includes("token=private")),
    false,
    "invalid raw URL reached trusted UI or web storage",
  );
  assert.equal(await installedProcessCount(), 1);
  await cold.page.screenshot({
    path: path.join(artifacts, "invalid-url-no-trusted-effect.png"),
    fullPage: true,
  });
  await assertNoPageErrors(cold, "deep-link runtime");

  const executableHash = fileHash(installedExe);
  const installerHash = fileHash(installer);
  await writeFile(
    path.join(artifacts, "deep-link-runtime-trace.json"),
    `${JSON.stringify(
      {
        installedExecutable: installedExe,
        executableSha256: executableHash,
        installerSha256: installerHash,
        registry,
        coldStart: { url: "yappers://devices", route: "Devices", focused: true },
        running: {
          url: "yappers://activity",
          route: "All network activity",
          focused: true,
        },
        hiddenRestore: { visible: true, focused: true, route: "Devices" },
        rapidActivation: {
          attempts: 12,
          finalProcessCount: 1,
          trustedHeadingTransitions: rapidHeadings,
        },
        invalidUrl: {
          trustedRouteChanged: false,
          rawUrlInTrustedSurface: false,
          finalProcessCount: 1,
        },
      },
      null,
      2,
    )}\n`,
  );
  process.stdout.write(`installed deep-link runtime smoke passed; evidence: ${artifacts}\n`);
} catch (error) {
  failure = error;
  throw error;
} finally {
  if (browser !== null) {
    await browser.close().catch(() => {});
  }
  if (primaryPid !== null) {
    await terminatePid(primaryPid, "deep-link primary", false);
  }
  for (const pid of runningPids) {
    await terminatePid(pid, "deep-link cleanup", false);
  }
  uninstall();
  try {
    await rm(installRoot, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
  } catch (error) {
    if (failure === null) throw error;
  }
}

function install() {
  const result = spawnSync(
    installer,
    ["/S", "/NS", `/D=${installDir}`],
    { encoding: "utf8", windowsHide: true },
  );
  assert.equal(
    result.status,
    0,
    `installer failed: ${(result.stderr || result.stdout || "").trim()}`,
  );
}

function uninstall() {
  if (spawnSync("powershell.exe", [
    "-NoProfile",
    "-Command",
    `Test-Path -LiteralPath '${escapePowerShell(uninstaller)}'`,
  ], { encoding: "utf8", windowsHide: true }).stdout.trim() !== "True") {
    return;
  }
  spawnSync(uninstaller, ["/S", "/NS"], { stdio: "ignore", windowsHide: true });
}

async function launchDirect(label) {
  const port = reservePortSync();
  const env = activationEnvironment(port, label);
  const child = spawn(installedExe, [], { env, stdio: "ignore", windowsHide: false });
  assert.ok(child.pid !== undefined, `${label} process has no pid`);
  runningPids.add(child.pid);
  const attached = await attachToPort(port, label);
  return { ...attached, pid: child.pid };
}

async function attachToPort(port, label) {
  const endpoint = `http://127.0.0.1:${port}`;
  await waitFor(async () => {
    try {
      return (await fetch(`${endpoint}/json/version`)).ok;
    } catch {
      return false;
    }
  }, startupTimeoutMs, `${label} WebView2 CDP endpoint did not start`);
  const attached = await chromium.connectOverCDP(endpoint);
  const context = attached.contexts()[0];
  assert.ok(context, `${label} did not expose a WebView2 context`);
  await waitFor(() => context.pages().length > 0, 5_000, `${label} exposed no page`);
  const page = context.pages()[0];
  const pageErrors = [];
  page.on("pageerror", (error) => pageErrors.push(error.message));
  page.on("console", (message) => {
    if (message.type() !== "error") return;
    const location = message.location();
    if (
      message.text().includes("404 (Not Found)") &&
      location.url.endsWith("/favicon.ico")
    ) {
      return;
    }
    pageErrors.push(`console: ${message.text()}`);
  });
  await page.waitForLoadState("domcontentloaded");
  return { browser: attached, page, pageErrors };
}

async function prepareReadyAccount(page) {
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
  // The display name is required: onboarding never ends without one.
  await card("profile").locator('input[autocomplete="name"]').fill("Deep Links");
  await primary("profile").click();
  await primary("ready").click();
  await page.getByRole("link", { name: "People", exact: true }).waitFor();
  await page.getByRole("link", { name: "People", exact: true }).click();
  await page.getByRole("heading", { name: "People", exact: true }).waitFor();
  seedWords.fill("");
}

function activateUrl(url, env) {
  assert.match(url, /^yappers:\/\/[a-z?=.-]+$/u);
  const command = `Start-Process -FilePath '${escapePowerShell(url)}'`;
  const result = spawnSync(
    "powershell.exe",
    ["-NoProfile", "-Command", command],
    { env, encoding: "utf8", windowsHide: true },
  );
  assert.equal(
    result.status,
    0,
    `protocol activation failed: ${(result.stderr || result.stdout || "").trim()}`,
  );
}

function activationEnvironment(port, label) {
  return {
    ...process.env,
    HUB_DATA_DIR: dataDir,
    HUB_NETWORK_DISABLED: "1",
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port} --lang=en-US`,
    WEBVIEW2_USER_DATA_FOLDER: path.join(runtimeRoot, `webview-${label}`),
  };
}

function assertExactProtocolRegistration() {
  const key = "HKCU\\Software\\Classes\\iroh-hub";
  const protocol = spawnSync("reg.exe", ["query", key, "/v", "URL Protocol"], {
    encoding: "utf8",
    windowsHide: true,
  });
  assert.equal(protocol.status, 0, "installer did not register URL Protocol");
  const command = spawnSync(
    "reg.exe",
    ["query", `${key}\\shell\\open\\command`, "/ve"],
    { encoding: "utf8", windowsHide: true },
  );
  assert.equal(command.status, 0, "installer did not register protocol open command");
  assert.ok(
    command.stdout.toLocaleLowerCase("en").includes(installedExe.toLocaleLowerCase("en")),
    "protocol command does not target installed executable",
  );
  return {
    scheme: "yappers",
    urlProtocolRegistered: true,
    commandTargetsInstalledExecutable: true,
  };
}

async function assertNoExistingHubInstall() {
  const result = spawnSync(
    "reg.exe",
    ["query", "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Yappers"],
    { stdio: "ignore", windowsHide: true },
  );
  assert.notEqual(result.status, 0, "existing Yappers installation found; refusing to replace it");
}

async function assertNoHubProcesses() {
  assert.equal(await installedProcessCount(true), 0, "Yappers is already running");
}

async function waitForSingleInstalledProcess() {
  await waitFor(
    async () => (await installedProcessIds()).length === 1,
    10_000,
    "installed activation did not converge to one product process",
  );
  return (await installedProcessIds())[0];
}

async function installedProcessCount(anyPath = false) {
  return (await installedProcessIds(anyPath)).length;
}

async function installedProcessIds(anyPath = false) {
  const filter = anyPath
    ? ""
    : ` | Where-Object { $_.Path -eq '${escapePowerShell(installedExe)}' }`;
  const script = `(Get-Process -Name 'yappers' -ErrorAction SilentlyContinue${filter} | Select-Object -ExpandProperty Id) -join ','`;
  const result = spawnSync(
    "powershell.exe",
    ["-NoProfile", "-Command", script],
    { encoding: "utf8", windowsHide: true },
  );
  assert.equal(result.status, 0, "failed to inspect installed process count");
  const output = result.stdout.trim();
  return output === ""
    ? []
    : output.split(",").map((value) => Number.parseInt(value, 10));
}

async function closeMainWindow(page) {
  await page.evaluate(() =>
    window.__TAURI_INTERNALS__.invoke("plugin:window|close", { label: "main" }),
  );
}

async function isMainWindowVisible(page) {
  return page.evaluate(() =>
    window.__TAURI_INTERNALS__.invoke("plugin:window|is_visible", { label: "main" }),
  );
}

async function assertFocused(page, label) {
  await waitFor(
    () => page.evaluate(() => document.hasFocus()),
    5_000,
    `${label} did not focus the main window`,
  );
}

async function primaryHeading(page) {
  return page.locator("main h1").first().innerText();
}

async function startHeadingTrace(page) {
  return page.evaluate(() => {
    const trace = [];
    const observer = new MutationObserver(() => {
      const heading = document.querySelector("main h1")?.textContent?.trim();
      if (heading && trace.at(-1) !== heading) trace.push(heading);
    });
    observer.observe(document.body, { childList: true, subtree: true, characterData: true });
    window.__HUB_DEEP_LINK_HEADING_TRACE__ = { observer, trace };
    return true;
  });
}

async function stopHeadingTrace(page) {
  return page.evaluate(() => {
    const state = window.__HUB_DEEP_LINK_HEADING_TRACE__;
    state?.observer.disconnect();
    const trace = state?.trace ?? [];
    delete window.__HUB_DEEP_LINK_HEADING_TRACE__;
    return trace;
  });
}

async function assertNoPageErrors(app, label) {
  await app.page.waitForTimeout(250);
  assert.deepEqual(app.pageErrors, [], `${label} emitted a page error`);
}

async function terminatePid(pid, label, required = true) {
  if (!Number.isInteger(pid) || pid <= 0) return;
  const result = spawnSync("taskkill.exe", ["/PID", String(pid), "/T", "/F"], {
    encoding: "utf8",
    windowsHide: true,
  });
  if (required) {
    assert.ok(
      result.status === 0 || result.status === 128,
      `${label} taskkill failed: ${(result.stderr || result.stdout || "").trim()}`,
    );
  }
  runningPids.delete(pid);
  await waitFor(
    async () => !(await installedProcessIds()).includes(pid),
    5_000,
    `${label} did not exit`,
  ).catch((error) => {
    if (required) throw error;
  });
}

function reservePortSync() {
  const script = [
    "$listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)",
    "$listener.Start()",
    "$port = ([System.Net.IPEndPoint]$listener.LocalEndpoint).Port",
    "$listener.Stop()",
    "Write-Output $port",
  ].join("; ");
  const result = spawnSync("powershell.exe", ["-NoProfile", "-Command", script], {
    encoding: "utf8",
    windowsHide: true,
  });
  assert.equal(result.status, 0, "failed to reserve a CDP port");
  const port = Number.parseInt(result.stdout.trim(), 10);
  assert.ok(Number.isInteger(port) && port > 0);
  return port;
}

function fileHash(file) {
  const result = spawnSync(
    "powershell.exe",
    ["-NoProfile", "-Command", `(Get-FileHash -Algorithm SHA256 -LiteralPath '${escapePowerShell(file)}').Hash.ToLowerInvariant()`],
    { encoding: "utf8", windowsHide: true },
  );
  assert.equal(result.status, 0, `failed to hash ${file}`);
  assert.match(result.stdout.trim(), /^[0-9a-f]{64}$/u);
  return result.stdout.trim();
}

function assertChildPath(parent, child) {
  const relative = path.relative(path.resolve(parent), path.resolve(child));
  assert.ok(
    relative.length > 0 &&
      relative !== ".." &&
      !relative.startsWith(`..${path.sep}`) &&
      !path.isAbsolute(relative),
    `unsafe runtime path: ${child}`,
  );
}

function escapePowerShell(value) {
  return value.replaceAll("'", "''");
}

async function waitFor(predicate, timeoutMs, message) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (await predicate()) return;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error(message);
}
