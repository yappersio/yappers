// Preparation-only until explicitly invoked with launch --exe ... .
// No builds, dev server, installed-package changes, or existing account reuse.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import { access, mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { createInterface } from "node:readline/promises";
import { setTimeout as delay } from "node:timers/promises";
import { cast, giphyCast, demoFile, demoFileName, offlineFile, offlineFileName, executableDefault, sourceCommitReported,
  ffmpegDefault, storyboard } from "./config.mjs";
import { assertProduct, onboard } from "./ui.mjs";
import { startCapture, assemble } from "./capture.mjs";
import { playStory } from "./story.mjs";
import { playGiphyStory } from "./giphy.mjs";

const args = process.argv.slice(2);
const option = (name) => {
  const at = args.indexOf(name);
  return at < 0 ? undefined : args[at + 1];
};
if (args[0] !== "launch") {
  console.log("Hub three-client English demo — prepared, not running.\n");
  storyboard.forEach((line, index) => console.log(`${index + 1}. ${line}`));
  console.log(`\nWhen authorized: node e2e/demo/run.mjs launch\nDefault executable: ${executableDefault}`);
  console.log("Optional: --ffmpeg C:/ffmpeg/bin/ffmpeg.exe");
  console.log("GIPHY review video (two accounts, GIF scenes only): node e2e/demo/run.mjs launch --story giphy");
  console.log("Commands after onboarding: rehearse | record | stop. Each launch supports one take.");
} else {
  await launch();
}

async function launch() {
  assert.equal(process.platform, "win32", "This demo launcher targets the Windows WebView2 harness");
  const story = option("--story") ?? "full";
  assert.ok(["full", "giphy"].includes(story), "Unknown --story; use full or giphy");
  const team = story === "giphy" ? giphyCast : cast;
  const executable = option("--exe") ?? executableDefault;
  assert.ok(executable && path.isAbsolute(executable), "Supply the exact prebuilt executable with --exe");
  const ffmpeg = option("--ffmpeg") ?? ffmpegDefault;
  await access(executable);
  await access(ffmpeg);
  const hash = createHash("sha256");
  for await (const bytes of createReadStream(executable)) hash.update(bytes);
  const build = { executable, sha256: hash.digest("hex"),
    sourceCommitReported: option("--commit") ?? (executable === executableDefault ? sourceCommitReported : null) };
  // Dynamic import matters: the harness reads this policy at module evaluation.
  // Use the real configured network, never a preview backend or loopback-only simulation.
  process.env.HUB_E2E_NETWORK_MODE = "public";
  const harness = await import("../runtime/harness.mjs");
  const { chromium } = await import("playwright-core");
  const owner = await harness.createRuntimeRoot("hub-desktop-demo-");
  // The harness prepares 3-5 isolated clients; a shorter cast reserves the rest and never launches them.
  const ids = team.map((person) => person.id);
  while (ids.length < 3) ids.push(`reserved-${ids.length}`);
  const clients = (await harness.prepareRuntimeClients(owner, ids)).slice(0, team.length);
  const file = path.join(owner.path, demoFileName);
  await writeFile(file, demoFile, { flag: "wx" });
  const offlinePath = path.join(owner.path, offlineFileName);
  await writeFile(offlinePath, offlineFile, { flag: "wx" });
  // Real device preference: no live mic transmission while three instances share one machine.
  // A root-level file makes a fresh data root look like a legacy layout; the GIF story has no voice.
  for (const client of story === "giphy" ? [] : clients) {
    await writeFile(path.join(client.dataDir, "voice-settings.json"), JSON.stringify({
      devices: { inputDeviceId: null, outputDeviceId: null }, pushToTalk: true,
    }), { flag: "wx" });
  }
  const apps = [];
  const terminal = createInterface({ input: process.stdin, output: process.stdout });
  let activeCapture = null;
  let stopping = false;
  let used = false;
  let cleanupPromise;
  const cleanup = () => cleanupPromise ??= (async () => {
    stopping = true;
    terminal.close();
    await activeCapture?.stop().catch(() => {});
    const stopped = await Promise.allSettled(apps.filter(Boolean).map((app) => harness.stopDesktopClient(app)));
    if (stopped.some((result) => result.status === "rejected")) {
      console.error("A demo-owned process did not stop cleanly. No unrelated process was targeted.");
    }
    // Preserve demo state and footage for inspection. No recursive delete.
  })();
  const interrupted = () => { void cleanup(); };
  process.once("SIGINT", interrupted);
  process.once("SIGTERM", interrupted);
  try {
    console.log(`Isolated demo directory: ${owner.path}`);
    for (let i = 0; i < clients.length; i++) {
      const app = await harness.launchDesktopClient({ client: clients[i], executable, chromium });
      apps.push(app);
      app.page.setDefaultTimeout(30_000);
      // Existing debug builds depend on a separate dev server, which we never start implicitly.
      if (/^https?:\/\/(localhost|127\.0\.0\.1):1420\b/.test(app.page.url())) {
        throw new Error("Use a packaged/release build for this demo; no live dev-server dependency is allowed");
      }
      await onboard(app.page, team[i]);
      const maximize = app.page.getByRole("button", { name: "Maximize", exact: true });
      if (await maximize.isVisible()) await maximize.click();
      console.log(`${team[i].name} / ${team[i].theme} ready. Recording is OFF.`);
    }
    await writeFile(path.join(owner.path, "session.json"), JSON.stringify({
      build, language: "en", sameMachine: true,
      clients: apps.map((app, i) => ({ ...team[i], pid: app.appPid, endpoint: app.endpoint,
        dataDir: clients[i].dataDir, webviewDir: clients[i].webviewDir })),
    }, null, 2), { flag: "wx" });
    while (!stopping) {
      const command = (await terminal.question("demo> rehearse | record | stop: ")).trim();
      if (command === "stop") break;
      if (!["rehearse", "record"].includes(command)) continue;
      if (used) { console.log("This take changed real state. Stop and launch fresh isolated accounts for another take."); continue; }
      used = true;
      const recording = command === "record";
      const directory = path.join(owner.path, recording ? "recording" : "rehearsal");
      await mkdir(directory);
      const clips = [];
      const chapters = [];
      const lifecycle = [];
      const pages = apps.map((app) => app.page);
      let currentScene = "preflight";
      const play = story === "giphy" ? playGiphyStory : playStory;
      try {
        await play({
          pages, file, offlineFile: offlinePath,
          disconnect: async (index) => {
            assert.equal(activeCapture, null, "Stop recording before terminating a client");
            const app = apps[index];
            assert.ok(app, "Client is already offline");
            await harness.stopDesktopClient(app);
            lifecycle.push({ event: "process-stopped", person: team[index].name, pid: app.appPid, at: new Date().toISOString() });
            apps[index] = null;
            pages[index] = null;
            console.log(`${team[index].name}'s real process is stopped. Its account and Space membership are preserved.`);
          },
          restart: async (index) => {
            assert.equal(apps[index], null, "Client must be stopped before restart");
            const app = await harness.launchDesktopClient({ client: clients[index], executable, chromium });
            apps[index] = app;
            pages[index] = app.page;
            app.page.setDefaultTimeout(30_000);
            await assertProduct(app.page, team[index].experience);
            const maximize = app.page.getByRole("button", { name: "Maximize", exact: true });
            if (await maximize.isVisible()) await maximize.click();
            lifecycle.push({ event: "process-restarted", person: team[index].name, pid: app.appPid,
              sameDataDir: clients[index].dataDir, at: new Date().toISOString() });
          },
          quiet: async (name, person, work) => {
            currentScene = name;
            if (stopping) throw new Error("Demo stopped");
            const page = apps[person].page;
            await page.bringToFront();
            await assertProduct(page, team[person].experience);
            await work();
          },
          pause: async (message) => { await terminal.question(`${message}\n`); },
          shot: async (name, person, work) => {
            currentScene = name;
            if (stopping) throw new Error("Demo stopped");
            const page = apps[person].page;
            await page.bringToFront();
            await assertProduct(page, team[person].experience);
            await delay(1_000);
            console.log(`Scene: ${name} — ${team[person].name} / ${team[person].theme}`);
            const filename = `${String(chapters.length + 1).padStart(2, "0")}-${name}.mp4`;
            let stats;
            if (recording) activeCapture = await startCapture(page, ffmpeg, path.join(directory, filename));
            try {
              await delay(1_500);
              await work();
              await assertProduct(page, team[person].experience);
              await delay(3_000);
            } finally {
              if (activeCapture) {
                stats = await activeCapture.stop();
                activeCapture = null;
              }
            }
            if (recording) clips.push(filename);
            chapters.push({ name, person: team[person].name, theme: team[person].theme, ...stats });
          },
        });
        const output = recording ? await assemble(ffmpeg, directory, clips) : null;
        await writeFile(path.join(directory, "take.json"), JSON.stringify({
          completed: true, story, language: "en", audio: "none", sameMachine: true,
          capture: "real WebView2 frames; separate chronological shots; no native dialogs",
          chapters, lifecycle, build, output,
        }, null, 2));
        console.log(output ? `Video ready: ${output}` : "Rehearsal complete. No video was recorded.");
      } catch (error) {
        // Never dump page HTML, invite values or Playwright's filled-input call logs: first line only.
        console.error(`Scene error: ${String(error?.message ?? error).split("\n")[0].slice(0, 300)}`);
        for (let i = 0; i < apps.length; i++) {
          await apps[i].page.screenshot({ path: path.join(directory, `fail-${team[i].id}.png`) }).catch(() => {});
        }
        await writeFile(path.join(directory, "take.json"), JSON.stringify({ completed: false, failedScene: currentScene, chapters, lifecycle }, null, 2));
        console.error(`Take stopped at ${currentScene}. Inspect that UI before a fresh take. No finished video was declared.`);
      }
    }
  } finally {
    await cleanup();
    process.off("SIGINT", interrupted);
    process.off("SIGTERM", interrupted);
  }
}
