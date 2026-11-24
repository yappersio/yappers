// Resume the preserved take after the operator selected the approved logo.
// The original launch supervisor remains open to own Bob and Kevin.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { access, readFile, writeFile } from "node:fs/promises";
import net from "node:net";
import path from "node:path";
import { createInterface } from "node:readline/promises";
import { setTimeout as delay } from "node:timers/promises";
import { promisify } from "node:util";
import { chromium } from "playwright-core";
import { cast, ffmpegDefault, offlineFileName } from "./config.mjs";
import { assertProduct } from "./ui.mjs";
import { startCapture, assemble } from "./capture.mjs";
import { finishStory } from "./story.mjs";
import { launchOwnedProcess, terminateOwnedProcess, assertLoopbackPortOwnedByJob } from "../runtime/harness.mjs";

const root = process.argv[2];
assert.ok(root && path.isAbsolute(root) && path.basename(root).startsWith("hub-desktop-demo-"));
await access(path.join(root, ".hub-runtime-owner"));
const session = JSON.parse(await readFile(path.join(root, "session.json"), "utf8"));
const directory = path.join(root, "recording");
const take = JSON.parse(await readFile(path.join(directory, "take.json"), "utf8"));
assert.equal(take.completed, false);
assert.equal(take.chapters.at(-1)?.name, "return-workshop-kevin", "Resume only at the verified file-selection checkpoint");
const chapters = take.chapters;
const lifecycle = take.lifecycle;
const clips = chapters.map((c, i) => `${String(i + 1).padStart(2, "0")}-${c.name}.mp4`);
for (const clip of clips) await access(path.join(directory, clip));
const browsers = await Promise.all(session.clients.map(c => chromium.connectOverCDP(c.endpoint)));
const pages = browsers.map(b => b.contexts()[0].pages().find(p => !p.url().startsWith("devtools:")));
for (let i = 0; i < 3; i++) await assertProduct(pages[i], cast[i].experience);
const terminal = createInterface({ input: process.stdin, output: process.stdout });
let newAlice = null;
let activeCapture = null;
let currentScene = "approved-logo-selection";
const runFile = promisify(execFile);
try {
  await finishStory({
    pages, sharedFileName: "logo-Photoroom.png", initialFileSelected: true,
    offlineFile: path.join(root, offlineFileName),
    pause: async message => { await terminal.question(`${message}\n`); },
    disconnect: async index => {
      assert.equal(index, 0);
      assert.equal(activeCapture, null);
      const client = session.clients[index];
      const identity = await pages[0].evaluate(() => window.__TAURI_INTERNALS__.invoke("get_app_snapshot"));
      assert.equal(identity.account.profile?.displayName, "Alice");
      const pid = Number(client.pid);
      assert.ok(Number.isSafeInteger(pid) && pid > 0);
      const exe = session.build.executable.replaceAll("'", "''");
      await runFile("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command",
        `$demoProcess = Get-Process -Id ${pid} -ErrorAction Stop; if ($demoProcess.Path -ne '${exe}') { throw 'Demo executable mismatch' }; Stop-Process -InputObject $demoProcess -Force; $demoProcess.WaitForExit()`], { windowsHide: true });
      pages[0] = null;
      lifecycle.push({ event: "process-stopped", person: "Alice", pid, at: new Date().toISOString() });
      console.log("Alice's actual process is stopped. Bob and Kevin remain online.");
      await delay(1_000);
    },
    restart: async index => {
      assert.equal(index, 0);
      const listener = net.createServer();
      await new Promise(resolve => listener.listen(0, "127.0.0.1", resolve));
      const port = listener.address().port;
      await new Promise(resolve => listener.close(resolve));
      const client = session.clients[0];
      const env = { ...process.env, HUB_DATA_DIR: client.dataDir,
        WEBVIEW2_USER_DATA_FOLDER: client.webviewDir,
        WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port} --lang=en-US` };
      delete env.HUB_NETWORK_DISABLED;
      delete env.HUB_NETWORK_LOCAL_ONLY;
      delete env.HUB_DEFAULT_MAILBOX_CONFIG;
      newAlice = await launchOwnedProcess({ executable: session.build.executable, env, startupTimeoutMs: 60_000 });
      const endpoint = `http://127.0.0.1:${port}`;
      let ready = false;
      for (let i = 0; i < 120; i++) {
        try { ready = (await fetch(`${endpoint}/json/version`, { signal: AbortSignal.timeout(1_000) })).ok; } catch {}
        if (ready) break;
        await delay(500);
      }
      assert.ok(ready, "Alice CDP restart did not become ready");
      assertLoopbackPortOwnedByJob(port, newAlice.jobName);
      browsers[0] = await chromium.connectOverCDP(endpoint);
      pages[0] = browsers[0].contexts()[0].pages().find(p => !p.url().startsWith("devtools:"));
      await assertProduct(pages[0], cast[0].experience);
      const maximize = pages[0].getByRole("button", { name: "Maximize", exact: true });
      if (await maximize.isVisible()) await maximize.click();
      lifecycle.push({ event: "process-restarted", person: "Alice", pid: newAlice.appPid,
        sameDataDir: client.dataDir, at: new Date().toISOString() });
      await writeFile(path.join(root, "alice-restart.json"), JSON.stringify({ pid: newAlice.appPid, endpoint, dataDir: client.dataDir }));
    },
    shot: async (name, person, work) => {
      currentScene = name;
      const page = pages[person];
      await page.bringToFront();
      await assertProduct(page, cast[person].experience);
      await delay(1_000);
      const filename = `${String(chapters.length + 1).padStart(2, "0")}-${name}.mp4`;
      console.log(`Scene: ${name} — ${cast[person].name} / ${cast[person].theme}`);
      activeCapture = await startCapture(page, ffmpegDefault, path.join(directory, filename));
      let stats;
      try {
        await delay(1_500);
        await work();
        await assertProduct(page, cast[person].experience);
        await delay(3_000);
      } finally {
        stats = await activeCapture.stop();
        activeCapture = null;
      }
      clips.push(filename);
      chapters.push({ name, person: cast[person].name, theme: cast[person].theme, ...stats });
      await writeFile(path.join(directory, "take.json"), JSON.stringify({ completed: false, chapters, lifecycle, build: session.build }, null, 2));
    },
  });
  const output = await assemble(ffmpegDefault, directory, clips);
  await writeFile(path.join(directory, "take.json"), JSON.stringify({ completed: true,
    language: "en", audio: "none", sameMachine: true, sharedFile: "logo-Photoroom.png",
    capture: "real WebView2 frames; chronological shots; native pickers excluded",
    chapters, lifecycle, build: session.build, output }, null, 2));
  console.log(`Video ready: ${output}`);
} catch (error) {
  await writeFile(path.join(directory, "take.json"), JSON.stringify({ completed: false, failedScene: currentScene, chapters, lifecycle, build: session.build }, null, 2));
  console.error(`Continuation stopped at ${currentScene}: ${error.name}`);
  process.exitCode = 1;
} finally {
  terminal.close();
  await activeCapture?.stop().catch(() => {});
  await Promise.allSettled(browsers.map(b => b.close()));
  if (newAlice) await terminateOwnedProcess(newAlice.child, "demo Alice restart");
}
