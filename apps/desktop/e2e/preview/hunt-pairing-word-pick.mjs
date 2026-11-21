// HUNT-pairing-1 probe (2026-11-21, hunt lane): the reverse-pairing word picker must not tell
// the approver which four words are right. Today "They match" turns on only for the exact right
// set, so trying sets until the button lights finds the words without looking at the new device.
// Expected after a fix: picking any four words enables "They match", and a wrong set fails the
// pairing on the host. Exits 1 while the picker is an oracle.
//
//   node e2e/preview/hunt-pairing-word-pick.mjs [--port 1438]
//
// Headless Edge (else bundled Chromium), its own preview server, both stopped on exit.

import { spawn } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { chromium } from "playwright-core";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..", "..");
const vite = path.join(desktopDir, "node_modules", "vite", "bin", "vite.js");
const portIndex = process.argv.indexOf("--port");
const port = portIndex > 0 ? Number(process.argv[portIndex + 1]) : 1438;
const origin = `http://127.0.0.1:${port}`;

/** The preview's comparison fixture (`e2e/product-shell-mock.mjs`, `previewComparison`). */
const RIGHT = ["merge", "live", "lumber", "hard"];
const WRONG = ["merge", "live", "lumber", "action"];

async function ready() {
  try { return (await fetch(origin)).ok; } catch { return false; }
}

async function main() {
  // Never measure another worktree's preview server on the same port.
  if (await ready()) throw new Error(`port ${port} is already serving; pick a free --port`);
  const server = spawn(process.execPath,
    [vite, "--configLoader", "runner", "--mode", "preview", "--host", "127.0.0.1", "--port", String(port), "--strictPort"],
    { cwd: desktopDir, stdio: "ignore", windowsHide: true });
  let browser = null;
  try {
    const deadline = Date.now() + 60_000;
    while (!(await ready())) {
      if (Date.now() > deadline) throw new Error("preview server did not start");
      if (server.exitCode !== null) throw new Error(`preview server exited with ${server.exitCode}`);
      await new Promise((resolve) => setTimeout(resolve, 200));
    }
    try { browser = await chromium.launch({ channel: "msedge", headless: true }); }
    catch { browser = await chromium.launch({ headless: true }); }
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    const enabledAfter = async (words) => {
      await page.goto(`${origin}/?scenario=devices-pairing-word-pick&look=night-dark&locale=en`);
      const picker = page.locator('[data-part="word-pick"]');
      await picker.waitFor({ state: "visible", timeout: 60_000 });
      for (const word of words) await picker.getByRole("button", { name: word, exact: true }).click();
      return picker.getByRole("button", { name: "They match", exact: true }).isEnabled();
    };
    const right = await enabledAfter(RIGHT);
    const wrong = await enabledAfter(WRONG);
    console.log(`right set -> "They match" enabled: ${right}`);
    console.log(`wrong set -> "They match" enabled: ${wrong}`);
    if (right && !wrong) {
      console.log("FAIL HUNT-pairing-1: the picker enables Match only for the right set, so trial and error reveals the words");
      process.exitCode = 1;
    } else {
      console.log("PASS: Match does not reveal which set is right");
    }
  } finally {
    if (browser !== null) await browser.close();
    server.kill();
  }
}

await main();
