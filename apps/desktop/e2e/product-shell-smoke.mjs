// Shell integration smoke against the current preview backend and product contracts.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdir, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";
import { runVisualSystemAudit } from "./visual-system-audit.mjs";
import { checkLook, checkStates } from "./shell-current-checks.mjs";

const desktopDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const repoRoot = path.resolve(desktopDir, "../..");
const target = path.join(repoRoot, "target");
const artifacts = path.resolve(repoRoot, process.env.HUB_UI_SHELL_ARTIFACTS ?? "target/desktop-ui-shell-smoke");
const relative = path.relative(target, artifacts);
assert.ok(relative && !relative.startsWith("..") && !path.isAbsolute(relative), "Artifacts must stay inside target");
await rm(artifacts, { recursive: true, force: true });
await mkdir(artifacts, { recursive: true });
await runVisualSystemAudit({ desktopDir, artifacts });
const port = 1432, url = `http://127.0.0.1:${port}`;
const server = spawn(process.execPath, [path.join(desktopDir, "node_modules/vite/bin/vite.js"),
  "--configLoader", "runner", "--mode", "preview", "--host", "127.0.0.1", "--port", String(port), "--strictPort"],
{ cwd: desktopDir, stdio: "ignore", windowsHide: true });
let browser;
const results = [];
try {
  for (let attempt = 0; attempt < 100; attempt += 1) {
    assert.equal(server.exitCode, null, "The task's Vite server exited (including a port collision)");
    try { if ((await fetch(url)).ok) break; } catch {}
    if (attempt === 99) throw Error("Vite did not become ready");
    await new Promise(resolve => setTimeout(resolve, 200));
  }
  const candidates = process.platform === "win32"
    ? ["C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe", "C:/Program Files/Microsoft/Edge/Application/msedge.exe"] : [undefined];
  for (const executablePath of candidates) {
    try { browser = await chromium.launch({ headless: true, ...(executablePath ? { executablePath } : {}) }); break; } catch {}
  }
  assert.ok(browser, "A Chromium browser is required");
  const newContext = browser.newContext.bind(browser);
  browser.newContext = async options => {
    const context = await newContext({ ...options, serviceWorkers: "block" });
    const loopback = address => ["127.0.0.1", "localhost", "[::1]"].includes(new URL(address).hostname);
    await context.route("**/*", route => loopback(route.request().url()) ? route.continue() : route.abort("blockedbyclient"));
    await context.routeWebSocket("**/*", socket => { if (loopback(socket.url())) socket.connectToServer(); else socket.close(); });
    return context;
  };
  for (const look of ["sky-light", "sky-dark", "night-dark", "lens-light", "lens-dark", "horizon-dark", "pixel-light", "pixel-dark", "relay-dark"])
    for (const locale of ["en", "tr"]) {
      await checkLook({ browser, url, artifacts, look, locale });
      results.push({ look, locale, status: "passed" });
      console.log("Shell", look, locale, "passed");
    }
  await checkStates({ browser, url, artifacts });
  console.log("UI shell smoke passed: nine looks × EN/TR, memory routes, shell lifetime, overlays, snapshot race, compact/a11y and route gates.");
} finally {
  await writeFile(path.join(artifacts, "shell-results.json"), JSON.stringify(results, null, 2));
  await browser?.close();
  server.kill();
}
