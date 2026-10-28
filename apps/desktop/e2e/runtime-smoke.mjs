import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { access, mkdir, mkdtemp, readFile, readdir, rm } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { chromium } from "playwright-core";
import {
  runtimeExecutable, assertRuntimeE2eExecutable, assertRuntimeE2ePayload,
} from "./runtime/runtime-feature.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..");
const repoRoot = path.resolve(desktopDir, "..", "..");
const executable =
  process.env.HUB_DESKTOP_EXE ?? runtimeExecutable(repoRoot);
const artifacts = path.join(repoRoot, "target", "desktop-runtime-smoke");
const startupTimeoutMs = 30_000;
const explicitTempRoot = process.env.HUB_RUNTIME_SMOKE_ROOT;
const keepTempRoot = process.env.HUB_RUNTIME_SMOKE_KEEP === "1";
const verifyExisting = process.env.HUB_RUNTIME_SMOKE_VERIFY_EXISTING === "1";
const useDefaultDataDir = process.env.HUB_RUNTIME_SMOKE_USE_DEFAULT_DATA_DIR === "1";

if (useDefaultDataDir) await assertRuntimeE2ePayload(executable, runtimeExecutable(repoRoot));
else await assertRuntimeE2eExecutable(executable);
await mkdir(artifacts, { recursive: true });
const tempRoot = explicitTempRoot
  ? path.resolve(explicitTempRoot)
  : await mkdtemp(path.join(os.tmpdir(), "hub-desktop-runtime-"));
if (explicitTempRoot) assertSafeExplicitRoot(tempRoot);
if (explicitTempRoot && !verifyExisting) {
  await rm(tempRoot, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
}
await mkdir(tempRoot, { recursive: true });
const raceDataDir = path.join(tempRoot, "race-data");
const primaryDataDir = useDefaultDataDir ? null : path.join(tempRoot, "primary-data");
const secondaryDataDir = path.join(tempRoot, "secondary-data");
const restoredDataDir = path.join(tempRoot, "restored-data");
const running = new Set();
let browser = null;
let runFailure = null;

if (verifyExisting) {
  await runExistingSmoke();
} else {
try {
  await proveColdStartSingleInstanceRace();

  const primary = await startApp(primaryDataDir, "primary");
  browser = primary.browser;
  const page = primary.page;

  await page.getByRole("heading", { name: "Your Yappers account" }).waitFor();
  await assertLayout(page);
  await page.waitForTimeout(250);
  await page.screenshot({ path: path.join(artifacts, "onboarding.png") });

  await page.getByRole("button", { name: "Import with seed" }).click();
  await page
    .getByText(
      "Import restores identity and root administrator authority on this device. Account history still requires an existing device or backup.",
      { exact: true },
    )
    .waitFor();
  await page.getByRole("button", { name: "Back" }).click();
  await page.getByRole("heading", { name: "Your Yappers account" }).waitFor();

  await page.getByRole("button", { name: "Create new account" }).click();
  await page.getByRole("heading", { name: "Back up your seed words" }).waitFor();
  const seedWords = await page.locator(".seed-grid li strong").allTextContents();
  assert.ok(seedWords.length >= 12, "backend must return a complete mnemonic");
  const phrase = seedWords.join(" ");

  await page.getByRole("button", { name: "I backed them up" }).click();
  await page.getByRole("heading", { name: "Verify your backup" }).waitFor();
  const verificationFields = page.locator(".verify-grid label");
  for (let index = 0; index < (await verificationFields.count()); index += 1) {
    const field = verificationFields.nth(index);
    const label = await field.locator("span").innerText();
    const position = Number.parseInt(label.match(/\d+/u)?.[0] ?? "", 10);
    assert.ok(Number.isInteger(position) && position > 0 && position <= seedWords.length);
    await field.locator("input").fill(seedWords[position - 1]);
  }
  await page.getByRole("button", { name: "Verify and continue" }).click();
  await page.getByRole("heading", { name: "Set up your profile" }).waitFor();
  assert.ok(
    !(await page.locator("body").innerText()).includes(phrase),
    "confirmed mnemonic must leave the DOM before the profile step",
  );
  // The display name is required: onboarding never ends without one.
  await page.getByLabel("Display name", { exact: true }).fill("Runtime");
  await page.getByRole("button", { name: "Save profile", exact: true }).click();
  await page.getByRole("button", { name: "Enter Yappers", exact: true }).click();
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  assert.equal(await page.locator(".seed-grid").count(), 0);
  assert.equal(await page.locator(".backup-flow").count(), 0);
  assert.ok(
    !(await page.locator("body").innerText()).includes(phrase),
    "confirmed mnemonic must leave the DOM",
  );

  const authoredProfile = await page.evaluate(() =>
    window.__TAURI_INTERNALS__.invoke("update_profile", {
      displayName: "Runtime profile",
      about: "must not restore from seed",
      status: "",
    }),
  );
  assert.equal(authoredProfile.account.state, "ready");
  assert.equal(authoredProfile.account.profile.displayName, "Runtime profile");

  const restored = await startApp(restoredDataDir, "seed-restore");
  await restored.page.getByRole("heading", { name: "Your Yappers account" }).waitFor();
  await restored.page.getByRole("button", { name: "Import with seed" }).click();
  const seedInputs = restored.page.locator('input[data-1p-ignore="true"]');
  assert.equal(
    await seedInputs.count(),
    seedWords.length,
    "seed import field count must match the exported mnemonic",
  );
  for (let index = 0; index < seedWords.length; index += 1) {
    await seedInputs.nth(index).fill(seedWords[index]);
  }
  await restored.page.getByRole("button", { name: "Import", exact: true }).click();
  await restored.page
    .getByRole("button", { name: "Enter Yappers", exact: true })
    .click();
  await restored.page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  const restoredSnapshot = await restored.page.evaluate(() =>
    window.__TAURI_INTERNALS__.invoke("get_app_snapshot"),
  );
  assert.equal(restoredSnapshot.account.state, "ready");
  assert.equal(restoredSnapshot.account.accountId, authoredProfile.account.accountId);
  assert.equal(restoredSnapshot.account.isAdmin, true);
  assert.equal(restoredSnapshot.account.profile, null, "seed restore must not recreate profile history");
  assert.deepEqual(restoredSnapshot.account.contacts, []);
  await assertSecretAbsentFromPage(restored.page, phrase, "seed restore");
  await restored.page.screenshot({ path: path.join(artifacts, "seed-restore.png") });
  await assertNoPageErrors(restored, "seed-restore");
  await restored.browser.close();
  await forceTerminateTree(restored.process, "seed restore");
  running.delete(restored.process);
  await assertSecretAbsentFromDirectory(restoredDataDir, phrase);

  seedWords.fill("");

  const activityButton = page.getByRole("button", {
    name: "Network activity",
    exact: true,
  });
  await activityButton.click();
  await page.getByRole("heading", { name: "Network activity" }).waitFor();
  await page.screenshot({ path: path.join(artifacts, "activity-sidebar.png") });
  await page.keyboard.press("Escape");
  await page.locator("#activity-sidebar").waitFor({ state: "detached" });
  await waitFor(
    () => activityButton.evaluate((button) => document.activeElement === button),
    1_000,
    "activity sidebar did not restore trigger focus",
  );

  await activityButton.click();
  await page.getByRole("button", { name: "Show all activity" }).click();
  await page.getByRole("heading", { name: "All network activity", exact: true }).waitFor();
  await page.getByRole("link", { name: "Home", exact: true }).click();
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();

  const settingsButton = page.getByRole("link", { name: "Settings", exact: true });
  await settingsButton.click();
  await page.getByRole("link", { name: "Content contribution", exact: true }).click();
  await page.getByRole("heading", { name: "Content contribution", exact: true }).waitFor();
  const settingsPanel = page.locator(".content-contribution-section");
  await settingsPanel.locator('.settings-toggle input[type="checkbox"]').first().check();
  await settingsPanel.getByLabel("Network").selectOption("allow_unknown");
  await settingsPanel.getByLabel("Battery").selectOption("allow_unknown");
  await settingsPanel.getByRole("button", { name: "Save" }).click();
  await waitFor(async () => {
    const settings = await page.evaluate(() =>
      window.__TAURI_INTERNALS__.invoke("get_content_resource_settings"),
    );
    return settings.enabled === true && settings.decision === "allowed";
  }, 2_000, "content settings did not persist");
  await page.screenshot({ path: path.join(artifacts, "content-settings.png") });

  await page.setViewportSize({ width: 720, height: 520 });
  await assertLayout(page);
  await page.screenshot({ path: path.join(artifacts, "compact.png") });
  await page.setViewportSize({ width: 1060, height: 720 });

  await closeMainWindow(page);
  await waitFor(
    async () => !(await isMainWindowVisible(page)),
    5_000,
    "main window did not hide",
  );
  assert.equal(primary.process.exitCode, null, "close-to-tray must keep the process alive");

  const duplicate = launchApp(primaryDataDir, "duplicate");
  await waitForExit(duplicate.process, 10_000);
  assert.equal(duplicate.process.exitCode, 0, "secondary instance must exit successfully");
  running.delete(duplicate.process);
  await waitFor(
    () => isMainWindowVisible(page),
    5_000,
    "second launch did not restore the first window",
  );

  const distinct = await startApp(secondaryDataDir, "distinct");
  assert.equal(primary.process.exitCode, null);
  assert.equal(distinct.process.exitCode, null, "distinct HUB_DATA_DIR processes must coexist");
  await assertNoPageErrors(distinct, "distinct");
  await distinct.browser.close();
  browser = primary.browser;
  await forceTerminateTree(distinct.process, "distinct data directory");
  running.delete(distinct.process);

  await assertNoPageErrors(primary, "primary");
  await browser.close();
  browser = null;
  await forceTerminateTree(primary.process, "primary forced restart");
  running.delete(primary.process);

  const restarted = await startApp(primaryDataDir, "forced-restart");
  browser = restarted.browser;
  await restarted.page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  assert.equal(await restarted.page.locator(".seed-grid").count(), 0);
  assert.ok(!(await restarted.page.locator("body").innerText()).includes(phrase));
  await assertLayout(restarted.page);
  await restarted.page.screenshot({ path: path.join(artifacts, "restart.png") });
  await assertNoPageErrors(restarted, "forced-restart");

  process.stdout.write(`desktop runtime smoke passed; screenshots: ${artifacts}\n`);
} catch (error) {
  runFailure = error;
  throw error;
} finally {
  if (browser !== null) {
    await browser.close().catch(() => {});
  }
  for (const child of running) {
    if (child.exitCode === null && child.pid !== undefined) killTree(child.pid);
  }
  await new Promise((resolve) => setTimeout(resolve, 500));
  if (!keepTempRoot) {
    try {
      await rm(tempRoot, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
    } catch (error) {
      if (runFailure === null) throw error;
    }
  }
}
}

async function runExistingSmoke() {
  let installed = null;
  try {
    installed = await startApp(primaryDataDir, "installed-reinstall");
    browser = installed.browser;
    await installed.page.getByRole("heading", { name: "Home", exact: true }).waitFor();
    assert.equal(await installed.page.locator(".seed-grid").count(), 0);
    assert.equal(await installed.page.locator(".backup-flow").count(), 0);
    await assertLayout(installed.page);
    await installed.page.screenshot({ path: path.join(artifacts, "installed-reinstall.png") });
    await assertNoPageErrors(installed, "installed-reinstall");
    process.stdout.write(`desktop reinstall runtime smoke passed; screenshots: ${artifacts}\n`);
  } catch (error) {
    runFailure = error;
    throw error;
  } finally {
    if (browser !== null) {
      await browser.close().catch(() => {});
      browser = null;
    }
    if (installed?.process.pid !== undefined && installed.process.exitCode === null) {
      await forceTerminateTree(installed.process, "installed app cleanup");
      running.delete(installed.process);
    }
    await new Promise((resolve) => setTimeout(resolve, 500));
    if (!keepTempRoot) {
      try {
        await rm(tempRoot, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
      } catch (error) {
        if (runFailure === null) throw error;
      }
    }
  }
}

async function startApp(dataDir, label) {
  const launched = launchApp(dataDir, label);
  return attachApp(launched, label);
}

async function attachApp(launched, label) {
  const endpoint = `http://127.0.0.1:${launched.port}`;
  await waitFor(async () => {
    if (launched.process.exitCode !== null) {
      throw new Error(`${label} exited before WebView2 initialized`);
    }
    try {
      const response = await fetch(`${endpoint}/json/version`);
      return response.ok;
    } catch {
      return false;
    }
  }, startupTimeoutMs, `${label} WebView2 CDP endpoint did not start`);
  const attached = await chromium.connectOverCDP(endpoint);
  const context = attached.contexts()[0];
  assert.ok(context, `${label} did not expose a WebView2 context`);
  await waitFor(() => context.pages().length > 0, 5_000, `${label} did not expose a page`);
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
  return { ...launched, browser: attached, page, pageErrors };
}

async function proveColdStartSingleInstanceRace() {
  const firstPort = reservePortSync();
  const secondPort = reservePortSync();
  const first = launchApp(raceDataDir, "race-first", firstPort);
  const second = launchApp(raceDataDir, "race-second", secondPort);
  await waitFor(
    () => first.process.exitCode !== null || second.process.exitCode !== null,
    10_000,
    "cold-start secondary instance did not exit",
  );
  const alive = [first, second].filter((candidate) => candidate.process.exitCode === null);
  const exited = [first, second].filter((candidate) => candidate.process.exitCode !== null);
  assert.equal(
    alive.length,
    1,
    `cold-start race must leave one process alive; exit codes: ${first.process.exitCode}, ${second.process.exitCode}`,
  );
  assert.equal(exited.length, 1);
  assert.equal(exited[0].process.exitCode, 0, "cold-start secondary must exit successfully");
  running.delete(exited[0].process);

  const winner = await attachApp(alive[0], "race-winner");
  try {
    await winner.page.getByRole("heading", { name: "Your Yappers account" }).waitFor();
  } catch (error) {
    await winner.page.screenshot({
      path: path.join(artifacts, "cold-start-race-failure.png"),
      fullPage: true,
    });
    const diagnostic = await winner.page.evaluate(() => ({
      url: location.href,
      readyState: document.readyState,
      body: document.body?.innerText.slice(0, 500) ?? "",
    }));
    throw new Error(
      `cold-start winner did not reach onboarding: ${JSON.stringify({
        ...diagnostic,
        pageErrors: winner.pageErrors,
      })}`,
      { cause: error },
    );
  }
  await assertNoPageErrors(winner, "cold-start winner");
  await winner.browser.close();
  await forceTerminateTree(winner.process, "cold-start race winner");
  running.delete(winner.process);
}

function launchApp(dataDir, label, reservedPort = null) {
  const port = reservedPort ?? reservePortSync();
  const webviewData = path.join(tempRoot, `webview-${label}`);
  const env = { ...process.env };
  delete env.HUB_DEFAULT_MAILBOX_CONFIG;
  env.HUB_NETWORK_DISABLED = "1";
  delete env.HUB_DATA_DIR;
  if (dataDir === null) {
    env.LOCALAPPDATA = path.join(tempRoot, "local-app-data");
  } else {
    env.HUB_DATA_DIR = dataDir;
  }
  Object.assign(env, {
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port} --lang=en-US`,
    WEBVIEW2_USER_DATA_FOLDER: webviewData,
  });
  const child = spawn(executable, [], { env, stdio: "ignore", windowsHide: false });
  running.add(child);
  return { process: child, port };
}

function assertSafeExplicitRoot(candidate) {
  const safeParents = [path.join(repoRoot, "target"), os.tmpdir()].map((parent) =>
    path.resolve(parent),
  );
  const safe = safeParents.some((parent) => {
    const relative = path.relative(parent, candidate);
    return (
      relative.length > 0 &&
      relative !== ".." &&
      !relative.startsWith(`..${path.sep}`) &&
      !path.isAbsolute(relative)
    );
  });
  assert.ok(safe, "HUB_RUNTIME_SMOKE_ROOT must be a child of target or OS temp");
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
  });
  assert.equal(result.status, 0, "failed to reserve a CDP port");
  const port = Number.parseInt(result.stdout.trim(), 10);
  assert.ok(Number.isInteger(port) && port > 0);
  return port;
}

async function assertLayout(page) {
  const result = await page.evaluate(() => {
    const visibleControls = Array.from(document.querySelectorAll("button, input, textarea"))
      .filter((element) => {
        const style = getComputedStyle(element);
        const rect = element.getBoundingClientRect();
        return (
          style.visibility !== "hidden" &&
          style.display !== "none" &&
          rect.width > 0 &&
          rect.height > 0
        );
      })
      .map((element) => {
        const rect = element.getBoundingClientRect();
        return {
          label: element.getAttribute("aria-label") ?? element.textContent?.trim().slice(0, 80) ?? "",
          tag: element.tagName,
          left: rect.left,
          top: rect.top,
          right: rect.right,
          bottom: rect.bottom,
        };
      });
    return {
      innerWidth,
      innerHeight,
      scrollWidth: document.documentElement.scrollWidth,
      controlsInsideHorizontalViewport: visibleControls.every(
        (rect) => rect.left >= -1 && rect.right <= innerWidth + 1,
      ),
      clippedControls: visibleControls.filter(
        (rect) => rect.left < -1 || rect.right > innerWidth + 1,
      ),
    };
  });
  assert.ok(result.scrollWidth <= result.innerWidth + 1, "layout has horizontal overflow");
  assert.equal(
    result.controlsInsideHorizontalViewport,
    true,
    `a visible control is clipped horizontally: ${JSON.stringify(result.clippedControls)}`,
  );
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

async function assertNoPageErrors(app, label) {
  await app.page.waitForTimeout(250);
  assert.deepEqual(app.pageErrors, [], `${label} runtime emitted a page error`);
}

function killTree(pid) {
  spawnSync("taskkill.exe", ["/PID", String(pid), "/T", "/F"], { stdio: "ignore" });
}

async function forceTerminateTree(child, label) {
  if (child.exitCode !== null) return;
  assert.ok(child.pid !== undefined, `${label} process has no pid`);
  const result = spawnSync("taskkill.exe", ["/PID", String(child.pid), "/T", "/F"], {
    encoding: "utf8",
  });
  assert.equal(
    result.status,
    0,
    `${label} taskkill failed: ${(result.stderr || result.stdout).trim()}`,
  );
  await waitForExit(child, 5_000, `${label} did not exit after taskkill`);
  assert.notEqual(child.exitCode, null, `${label} exit was not observed`);
}

async function waitForExit(child, timeoutMs, message = "secondary instance did not exit") {
  if (child.exitCode !== null) return;
  await Promise.race([
    new Promise((resolve) => child.once("exit", resolve)),
    new Promise((_, reject) =>
      setTimeout(() => reject(new Error(message)), timeoutMs),
    ),
  ]);
}

async function assertSecretAbsentFromPage(page, secret, label) {
  const surfaces = await page.evaluate(() => {
    const storageEntries = (storage) =>
      Array.from({ length: storage.length }, (_, index) => {
        const key = storage.key(index) ?? "";
        return `${key}\n${storage.getItem(key) ?? ""}`;
      });
    return [
      document.body?.innerText ?? "",
      document.documentElement?.outerHTML ?? "",
      ...Array.from(document.querySelectorAll("input, textarea"), (element) => element.value),
      ...storageEntries(localStorage),
      ...storageEntries(sessionStorage),
    ];
  });
  assert.equal(
    surfaces.some((surface) => surface.includes(secret)),
    false,
    `${label} exposed mnemonic in page or web storage`,
  );
}

async function assertSecretAbsentFromDirectory(directory, secret) {
  const needle = Buffer.from(secret, "utf8");
  const pending = [directory];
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
          `mnemonic leaked as plaintext in ${candidate}`,
        );
      }
    }
  }
}

async function waitFor(predicate, timeoutMs, message) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (await predicate()) return;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error(message);
}
