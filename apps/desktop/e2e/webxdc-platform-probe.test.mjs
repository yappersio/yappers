// The platform smoke drives the real main-page script; this test runs that
// script against a fake Tauri bridge to prove it never persists account secrets.

import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import vm from "node:vm";

const probePath = new URL("./../src-tauri/src/webxdc/platform_probe.js", import.meta.url);

async function runProbe() {
  const source = (await readFile(probePath, "utf8"))
    .replace("__PROBE_ORIGIN__", JSON.stringify("http://127.0.0.1:40123"))
    .replace("__PROBE_REPORT__", JSON.stringify("report.json"))
    .replace("__PROBE_TOKEN__", JSON.stringify("test-token"));
  const reports = [];
  const storage = new Map();
  const errors = [];
  const watchdogCallbacks = [];
  let open = false;
  const invoke = async (command, args) => {
    switch (command) {
      case "accounts_list":
        return { accounts: [{ state: "ready" }] };
      case "accounts_bind_ui":
        return { slot: "account-1" };
      case "create_account":
        return {
          accountId: "abc123",
          verificationPositions: [0, 1, 2],
          backupWords: "alpha bravo charlie delta echo foxtrot",
        };
      case "webxdc_platform_status":
        return { available: true, platform: "linux" };
      case "webxdc_status":
        return open ? { open: true, account: "abc123" } : { open: false };
      case "webxdc_e2e_open_hostile":
        open = true;
        return {
          open: true,
          available: true,
          account: "abc123",
          inPrivate: true,
          proxyPort: 40123,
          contentRules: null,
        };
      case "webxdc_e2e_probe_snapshot":
        return JSON.stringify(JSON.stringify({ listenerReady: true, done: true }));
      case "webxdc_e2e_updates":
        return [];
      // The popup check counts the process's native windows; this fake has none to count.
      case "webxdc_e2e_native_windows":
        return null;
      case "webxdc_e2e_deliver_update":
        return { open: true };
      case "webxdc_e2e_probe_proxy":
        return 2;
      case "webxdc_close":
        open = false;
        return { open: false, dataDirRemoved: true };
      case "webxdc_e2e_write_report":
        reports.push(JSON.parse(args.json));
        return undefined;
      default:
        throw new Error(`unexpected command ${command}`);
    }
  };
  const window = { addEventListener() {} };
  window.top = window;
  window.__TAURI_INTERNALS__ = { invoke };
  const context = {
    window,
    document: { readyState: "complete" },
    location: { href: "tauri://localhost/" },
    localStorage: {
      getItem: (key) => (storage.has(key) ? storage.get(key) : null),
      setItem: (key, value) => storage.set(key, String(value)),
      removeItem: (key) => storage.delete(key),
    },
    setTimeout: (callback, milliseconds) => {
      if (milliseconds >= 10_000) {
        watchdogCallbacks.push(callback);
        return { watchdog: true };
      }
      return setTimeout(callback, Math.min(milliseconds, 10));
    },
    clearTimeout: () => {},
    console: { error: (...args) => errors.push(args.join(" ")), log: () => {} },
  };
  vm.runInContext(source, vm.createContext(context), { filename: "platform_probe.js" });
  const deadline = Date.now() + 5_000;
  while (!reports.some((report) => report.stage === "finished") && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
  assert.ok(
    reports.some((report) => report.stage === "finished"),
    `the probe did not finish: ${JSON.stringify(errors)}`,
  );
  return {
    reports,
    storage,
    fireWatchdog: () => {
      for (const callback of watchdogCallbacks) callback();
    },
  };
}

test("the platform probe never writes the recovery words to its report or storage", async () => {
  const { reports, storage } = await runProbe();
  const reportText = JSON.stringify(reports);
  assert.ok(
    !reportText.includes("backupWords"),
    `the report carries the recovery phrase: ${reportText}`,
  );
  assert.ok(
    !reportText.includes("alpha bravo charlie"),
    `the report carries the recovery words: ${reportText}`,
  );
  const storageText = JSON.stringify([...storage.entries()]);
  assert.ok(
    !storageText.includes("alpha bravo charlie"),
    `localStorage carries the recovery words: ${storageText}`,
  );
  assert.equal(storage.size, 0, `the probe left state in localStorage: ${storageText}`);
});

test("a late watchdog does not overwrite the finished report", async () => {
  const { reports, fireWatchdog } = await runProbe();
  const written = reports.length;
  fireWatchdog();
  await new Promise((resolve) => setTimeout(resolve, 50));
  assert.equal(
    reports.length,
    written,
    "the watchdog wrote another report after the run finished",
  );
  const latest = reports.at(-1);
  assert.equal(latest.stage, "finished");
  assert.equal(latest.error, undefined, `the finished report became an error: ${latest.error}`);
});
